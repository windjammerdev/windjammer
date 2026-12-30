//! ADR-0002 for values of std types: a method a std module declares `&mut self` (`std::net::TcpStream::write_str`) changes
//! its receiver, so the local it is called on is declared `mut` (`WJ0051`). Such a program ran interpreted and was refused
//! by rustc when compiled. Positive cases (each way to write the type and to reach a value of it), negative cases
//! (methods declared `&self`, a program's own type of the same name), the refusal in every command, and the gate that
//! std's declarations and the runtime's receivers are the same.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use windjammer::check::local_mutability_sources;
use windjammer::diagnostics::{apply, Diagnostic};
use windjammer::ir::stdlib_tables::std_receivers;

fn found(files: &[(&str, &str)]) -> Vec<Diagnostic> {
    local_mutability_sources(
        &files
            .iter()
            .map(|(f, t)| (f.to_string(), t.to_string()))
            .collect::<Vec<_>>(),
    )
}

/// The names a one-file program must declare `mut`, by the text under the declaration's span.
fn names(src: &str) -> Vec<String> {
    let text = |d: &Diagnostic| {
        assert_eq!(d.code, "WJ0051", "{d:?}");
        let s = &d.secondary_spans[0];
        src[s.byte_start..s.byte_end].to_string()
    };
    found(&[("m.wj", src)]).iter().map(text).collect()
}

/// `src` with every fix applied: each adds `mut`, and nothing is left to report.
fn fixed(src: &str) -> String {
    let d = found(&[("m.wj", src)]);
    let edits: Vec<_> = apply::collect_edits(&d).into_values().flatten().collect();
    assert!(
        !edits.is_empty() && edits.iter().all(|e| e.replacement == "mut "),
        "the fix is `mut`: {edits:?}"
    );
    let out = apply::apply_edits(src, &edits).expect("edits apply");
    assert!(
        found(&[("m.wj", &out)]).is_empty(),
        "left after the fix:\n{out}"
    );
    out
}

const TALK: &str = "use std::net::TcpListener\nuse std::net::TcpStream\n\nfn talk() -> Result<(), string> {\n    let server = TcpListener::bind(\"127.0.0.1:0\")?\n    let client = TcpStream::connect(server.local_addr())?\n    client.write_str(\"hello\\n\")?\n    let conn = server.accept()?\n    let line = conn.read_line()?\n    println(\"${line.trim()} ${conn.local_addr() == client.peer_addr()}\")\n    Ok(())\n}\n\nfn main() {\n    match talk() {\n        Ok(_) => println(\"done\"),\n        Err(e) => println(\"error: ${e}\"),\n    }\n}\n";

fn wj(args: &[&str], dir: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_wj"))
        .args(args)
        .current_dir(dir)
        .env("NO_COLOR", "1")
        .env("WJ_CAPS", "off")
        .output()
        .unwrap()
}

#[test]
fn a_std_method_declared_mut_self_changes_the_binding() {
    assert_eq!(
        names(TALK),
        ["client", "conn"],
        "`accept(&self)`, `local_addr(&self)` and `peer_addr(&self)` change nothing"
    );
    let out = fixed(TALK);
    assert!(
        out.contains("let mut client = TcpStream::connect")
            && out.contains("let mut conn = server.accept()"),
        "{out}"
    );
}

#[test]
fn every_command_refuses_the_program_and_runs_it_once_fixed() {
    let dir = tempfile::TempDir::new().unwrap();
    std::fs::write(dir.path().join("m.wj"), TALK).unwrap();
    for args in [
        &["check", "m.wj"][..],
        &["run", "--interpret", "m.wj"],
        &["build", "--no-cargo", "-o", "out", "m.wj"],
    ] {
        let out = wj(args, dir.path());
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(!out.status.success(), "{args:?} accepts it:\n{text}");
        assert!(
            text.contains("error[WJ0051]: `client` is changed but is not declared `mut`"),
            "{args:?}:\n{text}"
        );
        assert!(
            text.contains("`write_str` changes `client` here"),
            "{args:?}:\n{text}"
        );
        assert!(
            !text.contains("hello true"),
            "{args:?}: nothing runs:\n{text}"
        );
    }
    let fix = wj(&["fix", "m.wj"], dir.path());
    assert!(
        fix.status.success(),
        "{}",
        String::from_utf8_lossy(&fix.stderr)
    );
    let run = wj(&["run", "--interpret", "m.wj"], dir.path());
    assert_eq!(
        String::from_utf8_lossy(&run.stdout),
        "hello true\ndone\n",
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
}

/// The type is found by what its name means, not by how it is spelled.
#[test]
fn every_way_to_name_the_type_is_the_same_type() {
    for (import, ty) in [
        ("use std::net::TcpStream\n", "TcpStream"),
        ("use std::net::TcpStream as Sock\n", "Sock"),
        ("use std::net::{TcpListener, TcpStream}\n", "TcpStream"),
        ("use std::net\n", "net::TcpStream"),
        ("use std::net as wire\n", "wire::TcpStream"),
        ("use std::net::*\n", "TcpStream"),
        ("", "std::net::TcpStream"),
        ("use std::net::TcpStream\ntype Conn = TcpStream\n", "Conn"),
    ] {
        let of = |line: &str| {
            names(&format!("{import}\nfn go() -> Result<(), string> {{\n    {line}\n    s.write_str(\"x\")?\n    Ok(())\n}}\n"))
        };
        assert_eq!(
            of(&format!("let s = {ty}::connect(\"h:1\")?")),
            ["s"],
            "{import}{ty}"
        );
        assert_eq!(
            of(&format!("let s: {ty} = make()")),
            ["s"],
            "{import}{ty}, annotated"
        );
        assert_eq!(
            of(&format!("let mut s = {ty}::connect(\"h:1\")?")),
            [""; 0],
            "{import}{ty}, declared `mut`"
        );
    }
}

#[test]
fn a_value_is_followed_through_fields_results_callees_loops_and_closures() {
    let src = "use std::net::TcpStream\n\nstruct Client {\n    sock: TcpStream,\n}\n\nimpl Client {\n    fn send(self, text: string) {\n        let _ = self.sock.write_str(text)\n    }\n}\n\nfn open() -> Result<TcpStream, string> {\n    TcpStream::connect(\"h:1\")\n}\n\nfn greet(s: TcpStream) {\n    let _ = s.write_str(\"hi\")\n}\n\nfn go() -> Result<(), string> {\n    let a = Client { sock: open()? }\n    let _ = a.sock.flush()\n    let b = Client { sock: open()? }\n    b.send(\"x\")\n    let c = open()?\n    greet(c)\n    let d = open()?\n    let e = || d.flush()\n    let _ = e()\n    let f = [open()?]\n    let _ = f[0].flush()\n    Ok(())\n}\n";
    assert_eq!(names(src), ["a", "b", "c", "d", "f"]);
    fixed(src);
    let looped = "use std::net::TcpStream\n\nfn all(conns: Vec<TcpStream>) {\n    for c in conns {\n        let _ = c.flush()\n    }\n}\n";
    let d = found(&[("m.wj", looped)]);
    assert_eq!(
        d.iter().map(|d| d.code.as_str()).collect::<Vec<_>>(),
        ["WJ0208"],
        "a loop writes through `mut conns`, as for any other element: {d:?}"
    );
}

/// The other rules that read the same facts judge a std value as they judge a program's own.
#[test]
fn a_shared_trait_receiver_and_a_parameter_given_away_are_refused_too() {
    let codes = |src: &str| {
        found(&[("m.wj", src)])
            .iter()
            .map(|d| d.code.clone())
            .collect::<Vec<_>>()
    };
    let through_trait = "use std::net::TcpStream\n\ntrait Out {\n    fn put(&self, text: string)\n}\n\nstruct Wire {\n    sock: TcpStream,\n}\n\nimpl Out for Wire {\n    fn put(self, text: string) {\n        let _ = self.sock.write_str(text)\n    }\n}\n";
    assert_eq!(
        codes(through_trait),
        ["WJ0203"],
        "the trait declares `&self` (ADR-0043)"
    );
    assert_eq!(
        codes(&through_trait.replace("write_str(text)", "peer_addr()")),
        [""; 0]
    );
    let given = "use std::net::TcpStream\n\nfn hand(s: TcpStream) -> TcpStream {\n    let _ = s.flush()\n    s\n}\n";
    assert_eq!(
        codes(given),
        ["WJ0211"],
        "the change is the caller's, and so is the value (SPEC-OWN-004)"
    );
    assert_eq!(codes(&given.replace("flush", "peer_addr")), [""; 0]);
}

/// A type is what the file that writes its name means by it.
#[test]
fn a_program_type_of_the_same_name_is_another_type() {
    let own = "struct TcpStream {\n    n: int,\n}\n\nimpl TcpStream {\n    fn flush(self) -> int {\n        self.n\n    }\n}\n\nfn go() -> int {\n    let s = TcpStream { n: 1 }\n    s.flush()\n}\n";
    assert_eq!(names(own), [""; 0], "its own `flush` reads");
    let std = "use std::net::TcpStream\n\npub fn open() -> Result<TcpStream, string> {\n    TcpStream::connect(\"h:1\")\n}\n\nfn go() -> Result<(), string> {\n    let t = open()?\n    t.flush()\n}\n";
    let both = found(&[("own.wj", own), ("wire.wj", std)]);
    let at: Vec<_> = both
        .iter()
        .map(|d| {
            (
                d.code.as_str(),
                d.primary_span
                    .as_ref()
                    .map(|s| s.file.to_string())
                    .unwrap_or_default(),
            )
        })
        .collect();
    assert_eq!(
        at,
        [("WJ0051", "wire.wj".to_string())],
        "each file by its own `TcpStream`"
    );
    let third = "use crate::wire::open\n\nfn go() -> Result<(), string> {\n    let u = open()?\n    u.flush()\n}\n";
    assert_eq!(
        found(&[("own.wj", own), ("wire.wj", std), ("user.wj", third)]).len(),
        2,
        "a result keeps the type its declaration names"
    );
    // its own `write_all` keeps what it is given, std's does not say so: `data` is changed here and not given away
    let keeps = "pub struct TcpStream {\n    sent: Vec<Vec<u8>>,\n}\n\nimpl TcpStream {\n    pub fn write_all(self, data: Vec<u8>) {\n        self.sent.push(data)\n    }\n}\n";
    let send = "use std::net::TcpStream\n\nfn send(s: TcpStream, data: Vec<u8>) {\n    data.push(10 as u8)\n    let _ = s.write_all(data)\n}\n";
    assert_eq!(
        found(&[("own.wj", keeps), ("wire.wj", send)]),
        [],
        "what a program's method keeps says nothing about std's"
    );
    let mixed = send.replace("use std::net::TcpStream", "use crate::own::TcpStream");
    assert_eq!(
        found(&[("own.wj", keeps), ("wire.wj", &mixed)])
            .iter()
            .map(|d| d.code.as_str())
            .collect::<Vec<_>>(),
        ["WJ0211"]
    );
    let inline = "use std::net::TcpStream\n\nmod fake {\n    pub struct TcpStream {\n        pub n: int,\n    }\n    impl TcpStream {\n        pub fn flush(self) -> int {\n            self.n\n        }\n    }\n    pub fn make() -> TcpStream {\n        TcpStream { n: 1 }\n    }\n    fn go() -> int {\n        let s = make()\n        s.flush()\n    }\n}\n";
    assert_eq!(
        names(inline),
        [""; 0],
        "a module's own type hides nothing outside of it and is not std's"
    );
}

#[test]
fn methods_that_only_read_or_hand_on_their_receiver_ask_for_nothing() {
    let src = "use std::net::{TcpListener, UdpSocket}\nuse std::net\n\nfn go() -> Result<(), string> {\n    let l = TcpListener::bind(\"h:1\")?\n    let u = UdpSocket::bind(\"h:1\")?\n    let _ = u.set_read_timeout(5)\n    let _ = u.recv_from(8)\n    println(\"${l.local_addr()}\")\n    let r = net::Request::get(\"http://h\")\n    let r2 = r.header(\"a\", \"b\")\n    let _ = r2.send()\n    Ok(())\n}\n";
    assert_eq!(
        names(src),
        [""; 0],
        "`&self`, and `mut self` that takes the value"
    );
}

/// What a std module declares and what the runtime behind it takes are one contract: a method that is `&mut self` on one
/// side only is accepted by the check and refused by rustc, or the other way around.
#[test]
fn std_declares_the_receivers_the_runtime_has() {
    let runtime = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("crates/windjammer-runtime/src");
    let mut compared = 0;
    let mut wrong = Vec::new();
    for (module, text) in runtime_modules(&runtime) {
        let file = syn::parse_file(&text).unwrap_or_else(|e| panic!("{module}: {e}"));
        for item in &file.items {
            let syn::Item::Impl(i) = item else { continue };
            let (None, syn::Type::Path(ty)) = (&i.trait_, &*i.self_ty) else {
                continue;
            };
            let ty = ty.path.segments.last().expect("a name").ident.to_string();
            let Some(declared) = std_receivers().named(&format!("std::{module}::{ty}")) else {
                continue;
            };
            for f in &i.items {
                let syn::ImplItem::Fn(f) = f else { continue };
                let Some(d) = declared.method(&f.sig.ident.to_string()) else {
                    continue;
                };
                let changes = f
                    .sig
                    .receiver()
                    .is_some_and(|r| r.reference.is_some() && r.mutability.is_some());
                compared += 1;
                if changes != d.changes_receiver {
                    wrong.push(format!(
                        "{}::{}: the runtime takes {}`&mut self`",
                        declared.path,
                        f.sig.ident,
                        if changes { "" } else { "no " }
                    ));
                }
            }
        }
    }
    assert!(compared > 100, "only {compared} methods compared");
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Every runtime source that is a std module's, with the module's name: `net.rs`, `log_mod.rs`, `platform/native/net.rs`.
fn runtime_modules(dir: &Path) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for folder in [
        dir.to_path_buf(),
        dir.join("platform/native"),
        dir.join("platform/wasm"),
    ] {
        for e in std::fs::read_dir(&folder).unwrap_or_else(|e| panic!("{}: {e}", folder.display()))
        {
            let p = e.unwrap().path();
            if p.extension().is_some_and(|x| x == "rs") {
                let module = p
                    .file_stem()
                    .unwrap()
                    .to_string_lossy()
                    .trim_end_matches("_mod")
                    .to_string();
                out.push((module, std::fs::read_to_string(&p).unwrap()));
            }
        }
    }
    out.sort();
    out
}
