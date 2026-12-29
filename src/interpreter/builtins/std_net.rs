//! `std::net` raw sockets (ADR-0032): `TcpStream`, `TcpListener`, `UdpSocket`.
//!
//! A socket value is a handle id (`Sock`). Every operation is `net_op(op, [id, args..])`, which goes
//! - live (no port): to the OS through `net_core`, the same source the compiled runtime wraps;
//! - `--record`: live, and logged as one event; `--replay`: answered from the log (no socket is opened);
//! - `--simulate`: to the virtual loopback network of the seeded world (`effect_port/sim_net.rs`).
//!
//! The capability gate checks `connect`/`bind` on their sink rows before the builtin runs; `UdpSocket.send_to`
//! asks it per datagram. Results are plain data (`Ok(id)`, bytes, strings), so the log can hold every one.

use super::*;
use crate::interpreter::effect_port::sim_net::{self, SocketOp};
use crate::interpreter::effect_port::Kind;
use crate::interpreter::native::{downcast, Native};
use crate::interpreter::net_core;
use std::any::Any;
use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

enum Live {
    Stream(net_core::Stream),
    Listener(net_core::Listener),
    Udp(net_core::Datagrams),
}

/// The sockets of one interpreter run (`Interpreter::net`), shared by its tasks, which run on their own OS threads one at
/// a time: live sockets by handle id, and the id sequence (live and simulated handles; replayed ones come from the log).
#[derive(Default)]
pub(crate) struct NetState {
    live: Mutex<HashMap<i128, Arc<Mutex<Live>>>>,
    next: AtomicI64,
}

impl NetState {
    fn table(&self) -> MutexGuard<'_, HashMap<i128, Arc<Mutex<Live>>>> {
        self.live.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// Run `f` on live socket `id`, holding only that socket (a blocking read never holds the table).
fn on_live<T>(net: &NetState, id: i128, f: impl FnOnce(&mut Live) -> T) -> Option<T> {
    let s = net.table().get(&id).cloned()?;
    let mut g = s.lock().unwrap_or_else(|p| p.into_inner());
    Some(f(&mut g))
}

/// A fresh handle id of this run.
pub(crate) fn next_id(it: &Interpreter) -> i128 {
    it.net.next.fetch_add(1, Ordering::Relaxed) as i128 + 1
}

/// The socket types that `std/net/mod.wj` declares.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SockKind {
    Stream,
    Listener,
    Udp,
}

impl SockKind {
    fn name(self) -> &'static str {
        match self {
            SockKind::Stream => "TcpStream",
            SockKind::Listener => "TcpListener",
            SockKind::Udp => "UdpSocket",
        }
    }
}

/// A socket handle. Dropping the last copy closes it (the peer reads end of stream).
pub(crate) struct Sock {
    id: i128,
    kind: SockKind,
    /// Where the socket lives, so dropping the handle closes it: the run's live table, or the simulated world's network.
    live: Option<Arc<NetState>>,
    sim: Option<sim_net::Network>,
}

impl Native for Sock {
    fn type_name(&self) -> &'static str {
        self.kind.name()
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

impl Drop for Sock {
    fn drop(&mut self) {
        if let Some(net) = &self.live {
            // taken out under the lock, closed after it
            let gone = net.live.try_lock().ok().and_then(|mut t| t.remove(&self.id));
            drop(gone);
        }
        if let Some(world) = &self.sim {
            sim_net::close(world, self.id);
        }
    }
}

fn sock_id(v: &Value, kind: SockKind) -> R<i128> {
    match downcast::<Sock>(v) {
        Some(s) if s.kind == kind => Ok(s.id),
        _ => Err(semantic(format!("expected a {}", kind.name()))),
    }
}

pub(crate) fn bytes_value(b: &[u8]) -> Value {
    Value::vec(b.iter().map(|x| Value::Int(*x as i128, IntTy::U8)).collect())
}

pub(crate) fn bytes_arg(it: &mut Interpreter, v: Option<&Value>, what: &str) -> R<Vec<u8>> {
    let v = v.cloned().ok_or_else(|| semantic(format!("`{what}` expects bytes")))?;
    let v = crate::interpreter::place::deref_value(crate::interpreter::place::strip_refs(v)?)?;
    if let Value::Str(s) = &v {
        return Ok(s.as_bytes().to_vec());
    }
    let mut out = Vec::new();
    for x in it.to_items(v)? {
        match x {
            Value::Int(n, _) if (0..=255).contains(&n) => out.push(n as u8),
            other => return Err(semantic(format!("`{what}` expects bytes (Vec<u8>), found {}", other.type_name()))),
        }
    }
    Ok(out)
}

fn result<T>(r: Result<T, String>, ok: impl FnOnce(T) -> Value) -> Value {
    match r {
        Ok(t) => Value::ok(ok(t)),
        Err(e) => Value::err(Value::str(e)),
    }
}

fn int(n: i128) -> Value {
    Value::Int(n, IntTy::I64)
}

/// The effect a logged operation belongs to (the log's `effect` field).
fn effect_of(op: SocketOp) -> &'static str {
    match op {
        SocketOp::Listen
        | SocketOp::Accept
        | SocketOp::ListenerAddr
        | SocketOp::BindUdp
        | SocketOp::RecvFrom => "net.listen",
        _ => "net.connect",
    }
}

/// One socket operation: live, recorded, replayed or simulated (see the module comment).
fn net_op(
    it: &mut Interpreter,
    op: SocketOp,
    args: Vec<Value>,
    live: fn(&mut Interpreter, &[Value]) -> R,
) -> R {
    match it.port_kind() {
        None => live(it, &args),
        Some(Kind::Simulate) => sim_net::answer(it, op, &args),
        Some(_) => it.port_call_with(effect_of(op), op.key(), &args, &mut |i, a| live(i, a)),
    }
}

/// `Ok(id)` from an operation that opens a handle becomes `Ok(handle)`.
fn handle(it: &mut Interpreter, v: Value, kind: SockKind) -> R {
    if let Value::Enum(e) = &v {
        if e.core() == Some(CoreType::Result) && e.idx == 0 {
            if let crate::interpreter::value::Payload::Tuple(p) = &e.payload {
                if let Some(Value::Int(id, _)) = p.first() {
                    let (live, sim) = match it.port_kind() {
                        None | Some(Kind::Record) => (Some(it.net.clone()), None),
                        Some(Kind::Simulate) => (None, sim_net::network_of(it)),
                        Some(Kind::Replay) => (None, None),
                    };
                    return Ok(Value::ok(Value::Native(Rc::new(Sock { id: *id, kind, live, sim }))));
                }
            }
            return Err(semantic("malformed socket handle"));
        }
    }
    Ok(v)
}

fn with_live<T>(it: &Interpreter, id: i128, f: impl FnOnce(&mut Live) -> Result<T, String>) -> Result<T, String> {
    on_live(&it.net, id, f).unwrap_or_else(|| Err("not connected".to_string()))
}

fn live_stream<T>(it: &Interpreter, a: &[Value], f: impl FnOnce(&mut net_core::Stream) -> Result<T, String>) -> Result<T, String> {
    let id = match a.first() {
        Some(Value::Int(n, _)) => *n,
        _ => return Err("not connected".into()),
    };
    with_live(it, id, |s| match s {
        Live::Stream(s) => f(s),
        _ => Err("not connected".into()),
    })
}

fn opened(it: &Interpreter, r: Result<Live, String>) -> Value {
    result(r, |s| {
        let id = next_id(it);
        it.net.table().insert(id, Arc::new(Mutex::new(s)));
        int(id)
    })
}

fn n_arg(a: &[Value], i: usize) -> i64 {
    match a.get(i) {
        Some(Value::Int(n, _)) => *n as i64,
        _ => 0,
    }
}

fn s_arg(a: &[Value], i: usize) -> String {
    match a.get(i) {
        Some(Value::Str(s)) => (**s).clone(),
        _ => String::new(),
    }
}

fn b_arg(a: &[Value], i: usize) -> Vec<u8> {
    match a.get(i) {
        Some(v @ Value::Vec(_)) => v.items().iter().map(|x| if let Value::Int(n, _) = x { *n as u8 } else { 0 }).collect(),
        _ => Vec::new(),
    }
}

fn live_connect(it: &mut Interpreter, a: &[Value]) -> R {
    let addr = s_arg(a, 0);
    let timeout = a.get(1).map(|_| net_core::timeout_of(n_arg(a, 1))).unwrap_or(None);
    Ok(opened(it, net_core::resolve_once(&addr).and_then(|xs| net_core::connect_resolved(&xs, timeout)).map(Live::Stream)))
}

fn live_listen(it: &mut Interpreter, a: &[Value]) -> R {
    Ok(opened(it, net_core::Listener::bind(&s_arg(a, 0)).map(Live::Listener)))
}

fn live_udp_bind(it: &mut Interpreter, a: &[Value]) -> R {
    Ok(opened(it, net_core::Datagrams::bind(&s_arg(a, 0)).map(Live::Udp)))
}

fn live_accept(it: &mut Interpreter, a: &[Value]) -> R {
    let r = with_live(it, match a.first() {
        Some(Value::Int(n, _)) => *n,
        _ => 0,
    }, |s| match s {
        Live::Listener(l) => l.accept(),
        _ => Err("not connected".into()),
    });
    Ok(opened(it, r.map(Live::Stream)))
}

fn live_udp<T>(it: &Interpreter, a: &[Value], f: impl FnOnce(&net_core::Datagrams) -> Result<T, String>) -> Result<T, String> {
    let id = match a.first() {
        Some(Value::Int(n, _)) => *n,
        _ => 0,
    };
    with_live(it, id, |s| match s {
        Live::Udp(u) => f(u),
        _ => Err("not connected".into()),
    })
}

fn live_listener_addr(it: &Interpreter, a: &[Value]) -> String {
    let id = match a.first() {
        Some(Value::Int(n, _)) => *n,
        _ => 0,
    };
    with_live(it, id, |s| {
        Ok(match s {
            Live::Listener(l) => l.local_addr(),
            Live::Udp(u) => u.local_addr(),
            Live::Stream(s) => s.local_addr(),
        })
    })
    .unwrap_or_default()
}

/// The live body of an operation on a stream.
fn stream_op(op: SocketOp) -> Option<fn(&mut Interpreter, &[Value]) -> R> {
    Some(match op {
        SocketOp::Read => |it, a| {
            Ok(result(live_stream(it, a, |s| s.read(n_arg(a, 1))), |b| {
                bytes_value(&b)
            }))
        },
        SocketOp::ReadExact => |it, a| {
            Ok(result(
                live_stream(it, a, |s| s.read_exact(n_arg(a, 1))),
                |b| bytes_value(&b),
            ))
        },
        SocketOp::ReadLine => |it, a| Ok(result(live_stream(it, a, |s| s.read_line()), Value::str)),
        SocketOp::WriteAll => |it, a| {
            Ok(result(
                live_stream(it, a, |s| s.write_all(&b_arg(a, 1))),
                |_| Value::Unit,
            ))
        },
        SocketOp::Flush => |it, a| Ok(result(live_stream(it, a, |s| s.flush()), |_| Value::Unit)),
        SocketOp::ShutdownWrite => |it, a| {
            Ok(result(live_stream(it, a, |s| s.shutdown_write()), |_| {
                Value::Unit
            }))
        },
        SocketOp::Shutdown => |it, a| {
            Ok(result(live_stream(it, a, |s| s.shutdown()), |_| {
                Value::Unit
            }))
        },
        SocketOp::SetTimeouts => |it, a| {
            Ok(result(
                live_stream(it, a, |s| s.set_timeouts(n_arg(a, 1), n_arg(a, 2))),
                |_| Value::Unit,
            ))
        },
        SocketOp::PeerAddr => |it, a| {
            Ok(Value::str(
                live_stream(it, a, |s| Ok(s.peer_addr())).unwrap_or_default(),
            ))
        },
        SocketOp::StreamAddr => |it, a| {
            Ok(Value::str(
                live_stream(it, a, |s| Ok(s.local_addr())).unwrap_or_default(),
            ))
        },
        SocketOp::Connect
        | SocketOp::ConnectTimeout
        | SocketOp::Listen
        | SocketOp::BindUdp
        | SocketOp::Accept
        | SocketOp::ListenerAddr
        | SocketOp::SendTo
        | SocketOp::RecvFrom
        | SocketOp::SetReadTimeout
        | SocketOp::UdpAddr => return None,
    })
}

/// The arguments of a logged operation on an open socket: the handle id, then the call's own arguments (bytes as
/// `Vec<u8>`). `name` is the method as called.
fn op_args(it: &mut Interpreter, id: i128, op: SocketOp, name: &str, a: &[Value]) -> R<Vec<Value>> {
    let mut out = vec![int(id)];
    match op {
        SocketOp::WriteAll => out.push(bytes_value(&bytes_arg(it, a.first(), name)?)),
        SocketOp::SendTo => {
            out.push(bytes_value(&bytes_arg(it, a.first(), name)?));
            out.push(Value::str(arg_str(a, 1, name)?.to_string()));
        }
        SocketOp::Read | SocketOp::ReadExact | SocketOp::RecvFrom | SocketOp::SetReadTimeout => {
            out.push(int(arg_int(a, 0, name)?))
        }
        SocketOp::SetTimeouts => {
            out.push(int(arg_int(a, 0, name)?));
            out.push(int(arg_int(a, 1, name)?));
        }
        SocketOp::ReadLine
        | SocketOp::Flush
        | SocketOp::ShutdownWrite
        | SocketOp::Shutdown
        | SocketOp::PeerAddr
        | SocketOp::StreamAddr
        | SocketOp::Connect
        | SocketOp::ConnectTimeout
        | SocketOp::Listen
        | SocketOp::BindUdp
        | SocketOp::Accept
        | SocketOp::ListenerAddr
        | SocketOp::UdpAddr => {}
    }
    Ok(out)
}

pub fn register(r: &mut Registry) {
    for t in [SockKind::Stream, SockKind::Listener, SockKind::Udp] {
        r.type_name(t.name());
    }
    // constructors: sink rows (the gate has run), then one logged operation that returns the handle id
    r.func("TcpStream::connect", |it, a| {
        let addr = arg_str(&a, 0, "TcpStream::connect")?.to_string();
        let v = net_op(it, SocketOp::Connect, vec![Value::str(addr)], live_connect)?;
        handle(it, v, SockKind::Stream)
    });
    r.func("TcpStream::connect_timeout", |it, a| {
        let addr = arg_str(&a, 0, "TcpStream::connect_timeout")?.to_string();
        let ms = arg_int(&a, 1, "TcpStream::connect_timeout")?;
        let v = net_op(
            it,
            SocketOp::ConnectTimeout,
            vec![Value::str(addr), int(ms)],
            live_connect,
        )?;
        handle(it, v, SockKind::Stream)
    });
    r.func("TcpListener::bind", |it, a| {
        let addr = arg_str(&a, 0, "TcpListener::bind")?.to_string();
        let v = net_op(it, SocketOp::Listen, vec![Value::str(addr)], live_listen)?;
        handle(it, v, SockKind::Listener)
    });
    r.func("UdpSocket::bind", |it, a| {
        let addr = arg_str(&a, 0, "UdpSocket::bind")?.to_string();
        let v = net_op(it, SocketOp::BindUdp, vec![Value::str(addr)], live_udp_bind)?;
        handle(it, v, SockKind::Udp)
    });
    macro_rules! stream_methods {
        ($($op:ident),*) => {
            $( stream_methods!($op as SocketOp::$op.name()); )*
        };
        ($op:ident as $name:expr) => {
            r.native("TcpStream", $name, |it, v, a| stream_call(it, v, SocketOp::$op, $name, &a));
        };
    }
    stream_methods!(
        Read,
        ReadExact,
        ReadLine,
        WriteAll,
        Flush,
        ShutdownWrite,
        Shutdown,
        SetTimeouts,
        PeerAddr,
        StreamAddr
    );
    // the bytes of the text, written as any others
    stream_methods!(WriteAll as "write_str");
    r.native("TcpListener", "accept", |it, v, _| {
        let id = sock_id(v, SockKind::Listener)?;
        cooperate(it, id, |l| match l {
            Live::Listener(l) => l.ready(),
            _ => true,
        })?;
        let out = net_op(it, SocketOp::Accept, vec![int(id)], live_accept)?;
        handle(it, out, SockKind::Stream)
    });
    r.native("TcpListener", "local_addr", |it, v, _| {
        let id = sock_id(v, SockKind::Listener)?;
        net_op(it, SocketOp::ListenerAddr, vec![int(id)], |it, a| {
            Ok(Value::str(live_listener_addr(it, a)))
        })
    });
    r.native("UdpSocket", "send_to", |it, v, a| {
        let id = sock_id(v, SockKind::Udp)?;
        let to = arg_str(&a, 1, "send_to")?;
        // every datagram is a connect to its destination
        it.cap_decide(
            &crate::ir::effect_facts::EffectKind::NetConnect,
            Some(to.as_str()),
        )?;
        let args = op_args(it, id, SocketOp::SendTo, "send_to", &a)?;
        net_op(it, SocketOp::SendTo, args, |it, a| {
            Ok(result(
                live_udp(it, a, |u| u.send_to(&b_arg(a, 1), &s_arg(a, 2))),
                |n| int(n as i128),
            ))
        })
    });
    r.native("UdpSocket", "recv_from", |it, v, a| {
        let id = sock_id(v, SockKind::Udp)?;
        cooperate(it, id, |l| match l {
            Live::Udp(u) => u.ready(),
            _ => true,
        })?;
        let args = op_args(it, id, SocketOp::RecvFrom, "recv_from", &a)?;
        net_op(it, SocketOp::RecvFrom, args, |it, a| {
            Ok(result(
                live_udp(it, a, |u| u.recv_from(n_arg(a, 1))),
                |(b, from)| Value::tuple(vec![bytes_value(&b), Value::str(from)]),
            ))
        })
    });
    r.native("UdpSocket", "set_read_timeout", |it, v, a| {
        let id = sock_id(v, SockKind::Udp)?;
        let args = op_args(it, id, SocketOp::SetReadTimeout, "set_read_timeout", &a)?;
        net_op(it, SocketOp::SetReadTimeout, args, |it, a| {
            Ok(result(
                live_udp(it, a, |u| u.set_read_timeout(n_arg(a, 1))),
                |_| Value::Unit,
            ))
        })
    });
    r.native("UdpSocket", "local_addr", |it, v, _| {
        let id = sock_id(v, SockKind::Udp)?;
        net_op(it, SocketOp::UdpAddr, vec![int(id)], |it, a| {
            Ok(Value::str(live_listener_addr(it, a)))
        })
    });
}

fn stream_call(it: &mut Interpreter, v: &Value, op: SocketOp, name: &str, a: &[Value]) -> R {
    let id = sock_id(v, SockKind::Stream)?;
    let live = stream_op(op).ok_or_else(|| semantic(format!("no TcpStream.{name}")))?;
    let args = op_args(it, id, op, name, a)?;
    let want = n_arg(&args, 1).max(1) as usize;
    let buffered: Option<fn(&[u8], usize) -> bool> = match op {
        SocketOp::Read => Some(|have, _| !have.is_empty()),
        SocketOp::ReadExact => Some(|have, want| have.len() >= want),
        SocketOp::ReadLine => Some(|have, _| have.contains(&b'\n')),
        _ => None,
    };
    if let Some(enough) = buffered {
        cooperate(it, id, |l| match l {
            Live::Stream(s) => enough(s.buffered(), want),
            _ => true,
        })?;
    }
    net_op(it, op, args, live)
}

fn other_tasks(it: &Interpreter) -> bool {
    it.sched.tasks.iter().filter(|t| !t.done).count() > 1
}

fn live_ready(net: &NetState, id: i128) -> bool {
    on_live(net, id, |l| match l {
        Live::Stream(s) => s.ready(),
        Live::Listener(l) => l.ready(),
        Live::Udp(u) => u.ready(),
    })
    .unwrap_or(true)
}

/// A live run with other tasks: wait for the socket on the scheduler (other tasks run meanwhile) instead of blocking the
/// thread, until `done` holds, the socket reaches end of stream, or its read timeout passes (then the operation itself reports
/// it). Not under the effect port: a recorded run must switch tasks exactly as its replay will, so there the call blocks.
fn cooperate(it: &mut Interpreter, id: i128, done: impl Fn(&Live) -> bool) -> R<()> {
    if it.port.is_some() || !other_tasks(it) {
        return Ok(());
    }
    let timeout = on_live(&it.net, id, |l| match l {
        Live::Stream(s) => s.read_timeout(),
        Live::Udp(u) => u.read_timeout(),
        Live::Listener(_) => None,
    })
    .flatten();
    let start = std::time::Instant::now();
    loop {
        let finished = on_live(&it.net, id, |l| done(l)).unwrap_or(true);
        if finished || timeout.is_some_and(|d| start.elapsed() >= d) {
            return Ok(());
        }
        if live_ready(&it.net, id) {
            // one read into the buffer: data (loop again) or end of stream (the operation sees it)
            let got = on_live(&it.net, id, |l| match l {
                Live::Stream(s) => s.pump().unwrap_or(0),
                _ => 0,
            })
            .unwrap_or(0);
            if got == 0 {
                return Ok(());
            }
            continue;
        }
        let tick = it.sched.clock.saturating_add(1_000_000);
        let net = it.net.clone();
        it.block_on(crate::interpreter::sched::Wait::Poll(Rc::new(move || live_ready(&net, id)), Some(tick)))?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every operation on an open socket is registered under its declared name, and a stream has a live body for exactly
    /// the operations of `TcpStream`.
    #[test]
    fn every_socket_method_is_registered_under_its_declared_name() {
        let r = Registry::standard();
        let mut streams = 0;
        for op in SocketOp::ALL {
            let Some((ty, name)) = op.key().split_once('.') else {
                assert!(r.has_function(op.key()), "{}", op.key());
                continue;
            };
            assert_eq!(op.name(), name);
            assert!(r.native_method(ty, name).is_some(), "{}", op.key());
            let stream = ty == SockKind::Stream.name();
            assert_eq!(stream_op(*op).is_some(), stream, "{}", op.key());
            streams += usize::from(stream);
        }
        assert!(streams >= 10, "{streams}");
        assert!(r.native_method("TcpStream", "write_str").is_some());
    }
}
