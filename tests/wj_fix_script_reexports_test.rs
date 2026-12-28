//! `wj fix` on a single-file script: the input path of `check::implicit_reexports` (ADR-0040) through the memoized
//! resolve phase. `tests/explicit_reexports_test.rs` drives the project shape (a directory with `wj.toml`); this drives
//! the script shape (`wj fix main.wj`, no manifest, the module tree found beside the file), where `resolve_phase` also
//! walks the script's modules and files.
//!
//! The assertions fail if `implicit_reexports` finds nothing (an empty re-exports set): `--check` would pass, the
//! `pub use` lines would not be written, and the fixed script would still be refused with WJ0194.

#[path = "common/scratch.rs"]
mod scratch;
use scratch::Scratch;
use std::path::Path;
use std::process::Command;

fn wj_bin() -> String {
    std::env::var("CARGO_BIN_EXE_wj").unwrap_or_else(|_| env!("CARGO_BIN_EXE_wj").to_string())
}

fn run(dir: &Path, args: &[&str]) -> (bool, String) {
    let o = Command::new(wj_bin())
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    (
        o.status.success(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        ),
    )
}

const MAIN: &str = "mod adapters\n\nuse adapters::Server\n\nfn main() {\n    let s = Server::new(8080)\n    println(\"${s.port} ${adapters::serve()}\")\n}\n";
const MOD: &str = "pub mod http\n";
const HTTP: &str = "pub struct Server {\n    pub port: int,\n}\n\nimpl Server {\n    pub fn new(port: int) -> Server {\n        Server { port: port }\n    }\n}\n\npub fn serve() -> int {\n    7\n}\n";

fn script(tag: &str) -> Scratch {
    let tmp = Scratch::new(&format!("fixscript-{tag}"));
    std::fs::create_dir_all(tmp.join("adapters")).unwrap();
    std::fs::write(tmp.join("main.wj"), MAIN).unwrap();
    std::fs::write(tmp.join("adapters/mod.wj"), MOD).unwrap();
    std::fs::write(tmp.join("adapters/http.wj"), HTTP).unwrap();
    tmp
}

#[test]
fn wj_fix_on_a_script_adds_the_missing_pub_use_lines_and_is_idempotent() {
    let tmp = script("fix");
    let (ok, text) = run(&tmp, &["check", "main.wj"]);
    assert!(
        !ok && text.contains("WJ0194"),
        "the script relies on the implicit rule:\n{text}"
    );

    let (ok, text) = run(&tmp, &["fix", "--check", "main.wj"]);
    assert!(!ok, "--check must fail while lines are missing:\n{text}");
    assert!(
        text.contains("pub use http::Server") && text.contains("pub use http::serve"),
        "both gaps are listed:\n{text}"
    );
    assert_eq!(
        std::fs::read_to_string(tmp.join("adapters/mod.wj")).unwrap(),
        MOD,
        "--check writes nothing"
    );

    let (ok, text) = run(&tmp, &["fix", "main.wj"]);
    assert!(ok, "{text}");
    let fixed = std::fs::read_to_string(tmp.join("adapters/mod.wj")).unwrap();
    assert!(
        fixed.contains("pub use http::Server") && fixed.contains("pub use http::serve"),
        "after wj fix:\n{fixed}"
    );
    assert_eq!(
        std::fs::read_to_string(tmp.join("main.wj")).unwrap(),
        MAIN,
        "main.wj must not change"
    );
    assert_eq!(
        std::fs::read_to_string(tmp.join("adapters/http.wj")).unwrap(),
        HTTP,
        "http.wj must not change"
    );

    let (ok, text) = run(&tmp, &["fix", "--check", "main.wj"]);
    assert!(ok, "a second fix would still change a file:\n{text}");
    let (ok, text) = run(&tmp, &["fix", "main.wj"]);
    assert!(ok, "{text}");
    assert_eq!(
        std::fs::read_to_string(tmp.join("adapters/mod.wj")).unwrap(),
        fixed,
        "idempotent"
    );

    let (ok, text) = run(&tmp, &["check", "main.wj"]);
    assert!(ok && !text.contains("WJ0194"), "{text}");
    let (ok, text) = run(&tmp, &["run", "--interpret", "main.wj"]);
    assert!(ok && text.contains("8080 7"), "{text}");
}
