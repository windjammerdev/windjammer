//! `std::sync::mpsc` channels over the cooperative scheduler.
//!
//! Sender/receiver liveness is tracked with tokens: a `Sender` value (and every copy of it the
//! interpreter makes) shares one token, `tx.clone()` mints a new one, and a token whose last copy is
//! gone no longer counts. That reproduces "the channel closes when every sender is dropped" for
//! scope exit and for closures finishing, without explicit drop bookkeeping.

use super::*;
use crate::interpreter::iter::IterSrc;
use crate::interpreter::native::{downcast, Native};
use crate::interpreter::sched::Wait;
use std::any::Any;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Weak;

pub struct EndToken;

pub struct Chan {
    q: RefCell<VecDeque<Value>>,
    cap: Option<usize>,
    senders: RefCell<Vec<Weak<EndToken>>>,
    receiver: RefCell<Weak<EndToken>>,
    /// ADR-0004 `std::sync::channel()`: `recv()` returns the value (panics when closed), `send` returns ().
    wj: bool,
}

impl Chan {
    pub fn has_message(&self) -> bool {
        !self.q.borrow().is_empty()
    }
    pub fn has_room(&self) -> bool {
        match self.cap {
            None => true,
            Some(c) => self.q.borrow().len() < c.max(1),
        }
    }
    pub fn senders_alive(&self) -> bool {
        let mut s = self.senders.borrow_mut();
        s.retain(|w| w.strong_count() > 0);
        !s.is_empty()
    }
    pub fn receiver_alive(&self) -> bool {
        self.receiver.borrow().strong_count() > 0
    }
}

struct SenderObj {
    chan: Rc<Chan>,
    _token: Rc<EndToken>,
}
struct ReceiverObj {
    chan: Rc<Chan>,
    _token: Rc<EndToken>,
}

/// An error of `std::sync::mpsc` without a payload a program can take out, with the texts Rust gives it.
#[derive(Clone, Copy)]
enum ChanErr {
    Send,
    TrySendFull,
    TrySendDisconnected,
    Recv,
}

impl ChanErr {
    /// Its type, `{:?}` and `{}`.
    fn texts(self) -> [&'static str; 3] {
        match self {
            ChanErr::Send => [
                "SendError",
                "SendError { .. }",
                "sending on a closed channel",
            ],
            ChanErr::TrySendFull => [
                "TrySendError",
                "TrySendError::Full(..)",
                "sending on a full channel",
            ],
            ChanErr::TrySendDisconnected => [
                "TrySendError",
                "TrySendError::Disconnected(..)",
                "sending on a closed channel",
            ],
            ChanErr::Recv => ["RecvError", "RecvError", "receiving on a closed channel"],
        }
    }

    fn value(self) -> Value {
        Value::err(Value::Native(Rc::new(self)))
    }
}

macro_rules! native_impl {
    ($t:ty, $name:literal) => {
        impl Native for $t {
            fn type_name(&self) -> &'static str {
                $name
            }
            fn as_any(&self) -> &dyn Any {
                self
            }
            fn for_each_value(&self, f: &mut dyn FnMut(&Value)) {
                for v in self.chan.q.borrow().iter() {
                    f(v);
                }
            }
        }
    };
}
native_impl!(SenderObj, "Sender");
native_impl!(ReceiverObj, "Receiver");

impl Native for ChanErr {
    fn type_name(&self) -> &'static str {
        self.texts()[0]
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn debug(&self) -> String {
        self.texts()[1].to_string()
    }
    fn display(&self) -> Option<String> {
        Some(self.texts()[2].to_string())
    }
}

fn new_sender(chan: &Rc<Chan>) -> Value {
    let token = Rc::new(EndToken);
    chan.senders.borrow_mut().push(Rc::downgrade(&token));
    Value::Native(Rc::new(SenderObj { chan: chan.clone(), _token: token }))
}

fn make_channel(cap: Option<usize>, wj: bool) -> Value {
    let rx_token = Rc::new(EndToken);
    let chan = Rc::new(Chan {
        q: RefCell::new(VecDeque::new()),
        cap,
        senders: RefCell::new(Vec::new()),
        receiver: RefCell::new(Rc::downgrade(&rx_token)),
        wj,
    });
    let tx = new_sender(&chan);
    let rx = Value::Native(Rc::new(ReceiverObj { chan, _token: rx_token }));
    Value::tuple(vec![tx, rx])
}

pub(crate) fn chan_of(v: &Value) -> R<(Rc<Chan>, bool)> {
    if let Some(s) = downcast::<SenderObj>(v) {
        return Ok((s.chan.clone(), true));
    }
    if let Some(r) = downcast::<ReceiverObj>(v) {
        return Ok((r.chan.clone(), false));
    }
    Err(semantic("expected a channel end"))
}

impl Interpreter {
    /// One blocking `recv` (None = disconnected) or a non-blocking attempt.
    pub(crate) fn chan_recv_item(&mut self, chan: &Rc<Chan>, try_only: bool) -> R<Option<Value>> {
        if !try_only {
            self.preempt()?;
            self.block_on(Wait::Recv(chan.clone(), None))?;
        }
        Ok(chan.q.borrow_mut().pop_front())
    }
}

pub(crate) fn receiver_iter(v: &Value, try_only: bool) -> Option<Value> {
    let r = downcast::<ReceiverObj>(v)?;
    Some(Value::Iter(IterState::new(IterSrc::Recv(r.chan.clone(), try_only))))
}

fn send(it: &mut Interpreter, tx: &Value, a: &[Value], blocking: bool) -> R {
    let (chan, _) = chan_of(tx)?;
    let v = raw_arg(a, 0, "send")?;
    it.preempt()?;
    if !chan.receiver_alive() {
        if chan.wj {
            return Err(panic_ctl("sending on a closed channel"));
        }
        let closed = if blocking {
            ChanErr::Send
        } else {
            ChanErr::TrySendDisconnected
        };
        return Ok(closed.value());
    }
    let wj = chan.wj;
    match chan.cap {
        Some(c) if !chan.has_room() => {
            if !blocking {
                return Ok(ChanErr::TrySendFull.value());
            }
            it.block_on(Wait::Room(chan.clone()))?;
            if !chan.receiver_alive() {
                return Ok(ChanErr::Send.value());
            }
            chan.q.borrow_mut().push_back(v);
            let _ = c;
        }
        Some(0) => {
            chan.q.borrow_mut().push_back(v);
            if blocking {
                it.block_on(Wait::Drained(chan.clone()))?;
            }
        }
        _ => chan.q.borrow_mut().push_back(v),
    }
    Ok(if wj { Value::Unit } else { Value::ok(Value::Unit) })
}

/// The argument with references followed (like `arg`) but handles/natives left intact.
pub(crate) fn raw_arg(args: &[Value], i: usize, what: &str) -> R<Value> {
    let v = args.get(i).cloned().ok_or_else(|| semantic(format!("`{}` is missing argument {}", what, i + 1)))?;
    crate::interpreter::place::strip_refs(v)
}

pub fn register(r: &mut Registry) {
    r.func("mpsc::channel", |_, _| Ok(make_channel(None, false)));
    r.func("mpsc::sync_channel", |_, a| Ok(make_channel(Some(arg_usize(&a, 0, "sync_channel")?), false)));
    r.func("sync::channel", |_, _| Ok(make_channel(None, true)));
    // `std::sync` graduation vocabulary (runtime `sync::{unbounded, sync_channel, send, recv}`)
    r.func("sync::unbounded", |_, _| Ok(make_channel(None, false)));
    r.func("sync::sync_channel", |_, a| Ok(make_channel(Some(arg_usize(&a, 0, "sync_channel")?), false)));
    r.func("sync::send", |it, a| {
        let tx = raw_arg(&a, 0, "send")?;
        send(it, &tx, &a[1..], true)?;
        Ok(tx)
    });
    r.func("sync::recv", |it, a| {
        let rx = raw_arg(&a, 0, "recv")?;
        let (chan, _) = chan_of(&rx)?;
        let got = it.chan_recv_item(&chan, false)?;
        Ok(Value::tuple(vec![rx, Value::option(got)]))
    });
    r.native("Sender", "send", |it, v, a| send(it, v, &a, true));
    r.native("Sender", "try_send", |it, v, a| send(it, v, &a, false));
    r.native("Sender", "clone", |_, v, _| Ok(new_sender(&chan_of(v)?.0)));
    // ADR-0004: another handle on the same queue (competing consumers), as in the compiled runtime
    r.native("Receiver", "clone", |_, v, _| {
        if chan_of(v)?.0.wj {
            Ok(v.clone())
        } else {
            Err(semantic("no method named `clone` found for `std::sync::mpsc::Receiver` (Rust's receivers are not clonable; `std::sync::channel()` receivers are)"))
        }
    });
    r.native("Receiver", "recv", |it, v, _| {
        let (chan, _) = chan_of(v)?;
        Ok(match (it.chan_recv_item(&chan, false)?, chan.wj) {
            (Some(x), true) => x,
            (None, true) => return Err(panic_ctl("receiving on a closed channel")),
            (Some(x), false) => Value::ok(x),
            (None, false) => ChanErr::Recv.value(),
        })
    });
    r.native("Receiver", "try_recv", |it, v, _| {
        let (chan, _) = chan_of(v)?;
        Ok(match it.chan_recv_item(&chan, true)? {
            Some(x) => Value::ok(x),
            None if chan.senders_alive() => {
                Value::err(Value::std_enum("TryRecvError", "Empty", 0, Payload::Unit))
            }
            None => Value::err(Value::std_enum(
                "TryRecvError",
                "Disconnected",
                1,
                Payload::Unit,
            )),
        })
    });
    r.native("Receiver", "recv_timeout", |it, v, a| {
        let (chan, _) = chan_of(v)?;
        let ns = super::time::duration_ns(&arg(&a, 0, "recv_timeout")?)?;
        it.preempt()?;
        let deadline = it.sched.clock.saturating_add(ns as u64);
        it.block_on(Wait::Recv(chan.clone(), Some(deadline)))?;
        let msg = chan.q.borrow_mut().pop_front();
        Ok(match msg {
            Some(x) => Value::ok(x),
            None if chan.senders_alive() => Value::err(Value::std_enum(
                "RecvTimeoutError",
                "Timeout",
                0,
                Payload::Unit,
            )),
            None => Value::err(Value::std_enum(
                "RecvTimeoutError",
                "Disconnected",
                1,
                Payload::Unit,
            )),
        })
    });
    for n in ["iter", "into_iter"] {
        r.native("Receiver", n, |_, v, _| receiver_iter(v, false).ok_or_else(|| semantic("not a receiver")));
    }
    r.native("Receiver", "try_iter", |_, v, _| receiver_iter(v, true).ok_or_else(|| semantic("not a receiver")));
}
