//! Who is at fault when the generated Rust does not compile (ADR-0042 section 3).
//!
//! The front end judges a program. When it accepts one and the backend refuses the generated code, the compiler is at
//! fault: `WJ0099`, with the backend's error in Windjammer terms as a description and a file to attach to a bug report.
//! A program the front end refuses keeps its translated error, and so does a method call on a value whose type the
//! compiler does not know: the front end leaves that call to the compiled build on purpose.
//!
//! The defects are planted: a `cargo` in front of the real one edits the generated Rust before it is compiled, so the
//! cases do not depend on a bug of today's code generator.
#![cfg(unix)]

#[path = "common/scratch.rs"]
mod scratch;
use scratch::Scratch;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;

const WJ: &str = env!("CARGO_BIN_EXE_wj");

/// One program in its own directory, and the `cargo` that spoils its generated `main.rs`.
struct Case {
    dir: Scratch,
}

struct Said {
    text: String,
    ok: bool,
}

impl Case {
    /// `edit`: a `sed` script for the generated `main.rs`; it must change the file.
    fn new(name: &str, program: &str, edit: &str) -> Case {
        let script = format!(
            "if [ -f main.rs ]; then\n  cp main.rs main.rs.before\n  sed '{edit}' main.rs.before > main.rs\n  cmp -s main.rs main.rs.before && echo 'NOTHING PLANTED' >&2\n  rm main.rs.before\nfi\n"
        );
        Case::with_script(name, program, if edit.is_empty() { "" } else { &script })
    }

    /// `script`: shell run in the generated crate before the real cargo.
    fn with_script(name: &str, program: &str, script: &str) -> Case {
        let dir = Scratch::new(name);
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        std::fs::create_dir_all(dir.join("p")).unwrap();
        std::fs::write(dir.join("p/main.wj"), program).unwrap();
        let cargo = dir.join("bin/cargo");
        std::fs::write(
            &cargo,
            format!("#!/bin/sh\n{script}exec '{}' \"$@\"\n", env!("CARGO")),
        )
        .unwrap();
        std::fs::set_permissions(&cargo, std::fs::Permissions::from_mode(0o755)).unwrap();
        Case { dir }
    }

    fn main(&self) -> PathBuf {
        self.dir.join("p/main.wj")
    }

    fn cache(&self) -> PathBuf {
        self.dir.join("cache")
    }

    fn wj(&self, args: &[&str]) -> Said {
        let path = format!(
            "{}:{}",
            self.dir.join("bin").display(),
            std::env::var("PATH").unwrap()
        );
        let out = Command::new(WJ)
            .args(args)
            .current_dir(&*self.dir)
            .env("PATH", path)
            .env("WJ_CARGO_TARGET_ROOT", self.cache())
            .env_remove("CARGO_TARGET_DIR")
            .env_remove("WJ_ERROR_FORMAT")
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            !text.contains("NOTHING PLANTED"),
            "the plant did not apply:\n{text}"
        );
        Said {
            text,
            ok: out.status.success(),
        }
    }

    fn run_compiled(&self) -> Said {
        self.wj(&["run", "--compiled", "p/main.wj"])
    }

    fn reports(&self) -> Vec<PathBuf> {
        let Ok(dir) = std::fs::read_dir(self.cache().join("reports")) else {
            return Vec::new();
        };
        dir.flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .collect()
    }
}

/// Every command that compiles a program.
const COMPILING: [&[&str]; 5] = [
    &["run", "--compiled", "p/main.wj"],
    &["run", "--verify", "p/main.wj"],
    &["build", "p/main.wj", "-o", "out"],
    &["build", "p/main.wj", "-o", "out", "--check"],
    &["build", "p/main.wj", "-o", "out", "--check", "--json"],
];

fn header(code: &str) -> String {
    format!("error[{code}]")
}

const CLEAN: &str = "fn double(n: int) -> int {\n    let twice = n * 2\n    twice\n}\n\nfn main() {\n    println(\"${double(21)}\")\n}\n";
/// `twice` becomes a text: rustc's E0308 at the function's last line.
const WRONG_TYPE: &str = "s/let twice = .*;/let twice = String::new();/";

#[test]
fn a_planted_codegen_defect_is_a_compiler_bug_in_every_command_that_compiles() {
    let case = Case::new("refusal-commands", CLEAN, WRONG_TYPE);
    for args in COMPILING {
        let said = case.wj(args);
        let t = &said.text;
        assert!(!said.ok, "{args:?} succeeded:\n{t}");
        let json = args.contains(&"--json");
        let internal = if json {
            "\"code\": \"WJ0099\"".to_string()
        } else {
            header("WJ0099")
        };
        assert!(
            t.contains(&internal),
            "{args:?} does not say it is a compiler bug:\n{t}"
        );
        assert!(
            t.contains("this is a bug in the compiler"),
            "{args:?}:\n{t}"
        );
        assert!(
            t.contains("expected `int`, found `string`"),
            "{args:?} lost what the backend said:\n{t}"
        );
        assert!(
            t.contains("p/main.wj"),
            "{args:?} names no `.wj` place:\n{t}"
        );
        for blamed in [
            header("WJ0003"),
            "\"code\": \"WJ0003\"".to_string(),
            "error[E0".to_string(),
            "rustc --explain".to_string(),
        ] {
            assert!(!t.contains(&blamed), "{args:?} says `{blamed}`:\n{t}");
        }
    }
}

#[test]
fn every_error_kind_of_a_clean_program_is_the_compilers() {
    let owned = "struct Bag { items: Vec<string> }\n\nfn count(b: Bag) -> int {\n    b.items.len() as int\n}\n\nfn main() {\n    let bag = Bag { items: [\"a\"] }\n    let n = count(bag)\n    println(\"${n}\")\n}\n";
    // (backend code, what it reads as, program, plant)
    let kinds = [
        ("E0308", "WJ0003", CLEAN, WRONG_TYPE),
        (
            "E0382",
            "WJ0007",
            owned,
            "s/let n = .*;/let gone = bag; let n = count(\\&bag);/",
        ),
        (
            "E0596",
            "WJ0008",
            owned,
            "s/let n = .*;/bag.items.push(String::new()); let n = count(\\&bag);/",
        ),
        (
            "E0599",
            "WJ0015",
            owned,
            "s/let n = .*;/let n = bag.size();/",
        ),
        (
            "E0425",
            "WJ0001",
            CLEAN,
            "s/let twice = .*;/let twice = nowhere;/",
        ),
        // at a call the program makes on a value whose type the compiler knows
        ("E0061", "WJ0013", owned, "s/items\\.len()/items.len(1)/"),
        // no Windjammer code of its own
        (
            "E0282",
            "",
            CLEAN,
            "s/let twice = .*;/let twice = 1; let lost = Vec::new();/",
        ),
    ];
    for (backend, reads_as, program, plant) in kinds {
        let case = Case::new(&format!("refusal-{backend}"), program, plant);
        let said = case
            .wj(&["build", "p/main.wj", "-o", "out", "--check", "--json"])
            .text;
        let report: serde_json::Value =
            serde_json::from_str(&said[said.find('{').unwrap()..=said.rfind('}').unwrap()])
                .unwrap_or_else(|e| panic!("{backend}: {e}\n{said}"));
        let errors: Vec<_> = report["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|d| d["severity"] == "error")
            .collect();
        let hit = errors
            .iter()
            .find(|d| d["backend"]["code"] == backend)
            .unwrap_or_else(|| panic!("no {backend}:\n{said}"));
        assert_eq!(hit["code"], "WJ0099", "{backend}:\n{said}");
        assert_eq!(hit["origin"], "internal", "{backend}");
        assert_eq!(hit["backend"]["tool"], "rustc", "{backend}");
        assert_eq!(
            hit["backend"]["reads_as"].as_str().unwrap_or(""),
            reads_as,
            "{backend}:\n{said}"
        );
        assert!(
            hit.get("fixes").is_none(),
            "{backend}: a compiler bug offers an edit of the program:\n{said}"
        );
    }
}

#[test]
fn the_report_holds_the_program_and_what_was_refused_and_no_path_of_this_machine() {
    let case = Case::new("refusal-report", CLEAN, WRONG_TYPE);
    let said = case.run_compiled().text;
    let reports = case.reports();
    assert_eq!(reports.len(), 1, "{said}");
    assert!(
        said.contains(&reports[0].display().to_string()),
        "the report is not named:\n{said}"
    );
    let text = std::fs::read_to_string(&reports[0]).unwrap();
    let r: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(r["program"]["main.wj"], CLEAN);
    assert!(
        r["generated"]["main.rs"]
            .as_str()
            .unwrap()
            .contains("String::new()"),
        "{text}"
    );
    assert!(r["generated"]["Cargo.toml"].is_string(), "{text}");
    assert!(
        r["backend_said"][0].as_str().unwrap().contains("E0308"),
        "{text}"
    );
    assert!(r["compiler"].as_str().unwrap().starts_with("wj "), "{text}");
    let program = r["program"].to_string();
    assert!(
        !program.contains(&case.dir.display().to_string()),
        "{program}"
    );

    // the same program refused again is the same report
    case.run_compiled();
    case.wj(&["build", "p/main.wj", "-o", "out"]);
    assert_eq!(case.reports().len(), 1);
}

#[test]
fn a_program_the_check_refuses_keeps_its_own_error() {
    let case = Case::new(
        "refusal-user-error",
        "fn main() {\n    let x: int = \"s\"\n    println(\"${x}\")\n}\n",
        "",
    );
    for args in COMPILING {
        let said = case.wj(args);
        assert!(!said.ok, "{args:?}");
        assert!(said.text.contains("WJ0003"), "{args:?}:\n{}", said.text);
        assert!(
            !said.text.contains("WJ0099"),
            "{args:?} blames the compiler:\n{}",
            said.text
        );
    }
    assert!(case.reports().is_empty());
}

/// `d` comes out of a tuple in a list: the compiler does not know its type, and `Deck` has no `to_uppercase`.
const OPEN_CALL: &str = "struct Deck { n: int }\n\nfn total(n: int) -> int {\n    let sum = n + 1\n    sum\n}\n\nfn main() {\n    let decks = [Deck { n: 1 }]\n    let pairs = decks.map(|d| (d, 1)).collect::<Vec<_>>()\n    for p in pairs {\n        let (d, _) = p\n        let count = total(1)\n        println(\"${count}\")\n        println(d.to_uppercase())\n    }\n}\n";

#[test]
fn a_call_on_a_value_of_unknown_type_is_judged_by_the_compiled_build() {
    let case = Case::new("refusal-open-call", OPEN_CALL, "");
    for args in COMPILING {
        let t = case.wj(args).text;
        assert!(
            t.contains("WJ0015") && t.contains("no method `to_uppercase` found for `Deck`"),
            "{args:?}:\n{t}"
        );
        assert!(
            t.contains("does not know the type of the value `to_uppercase` is called on"),
            "{args:?}:\n{t}"
        );
        assert!(
            !t.contains("WJ0099"),
            "{args:?} blames the compiler for the program's mistake:\n{t}"
        );
    }
    assert!(
        case.reports().is_empty(),
        "a mistake of the program is no bug report"
    );
}

#[test]
fn an_open_call_does_not_excuse_a_defect_elsewhere() {
    let good = OPEN_CALL.replace("d.to_uppercase()", "\"${d.n.abs()}\"");
    // another function: nothing about the open call
    let other = Case::new(
        "refusal-elsewhere",
        &good,
        "s/let sum = .*;/let sum = String::new();/",
    )
    .run_compiled()
    .text;
    assert!(
        other.contains(&header("WJ0099")) && !other.contains("does not know the type"),
        "{other}"
    );
    // the same function, another statement: still the compiler's, and the open call is named as a place to look
    let same = Case::new(
        "refusal-same-function",
        OPEN_CALL,
        "s/let count = .*;/let count: String = total(1);/",
    )
    .run_compiled()
    .text;
    assert!(same.contains(&header("WJ0099")), "{same}");
    assert!(same.contains(&header("WJ0015")), "{same}");
    assert!(
        same.contains("does not know the type of the value `to_uppercase` is called on (line 15)"),
        "{same}"
    );
}

#[test]
fn rust_the_package_brings_itself_is_not_the_compilers() {
    let own = "if [ -f main.rs ] && [ ! -f own.rs ]; then\n  echo 'pub fn f() -> i64 { String::new() }' > own.rs\n  echo 'mod own;' >> main.rs\nfi\n";
    let said = Case::with_script("refusal-own-rust", CLEAN, own)
        .run_compiled()
        .text;
    assert!(said.contains(&header("WJ0003")), "{said}");
    assert!(!said.contains("WJ0099"), "{said}");
}

#[test]
fn a_build_that_never_reached_the_compiler_is_no_compiler_bug() {
    let offline = "echo 'error: could not fetch the package index' >&2\nexit 101\n";
    let case = Case::with_script("refusal-no-compiler", CLEAN, offline);
    for args in [COMPILING[0], COMPILING[2]] {
        let said = case.wj(args);
        assert!(!said.ok);
        assert!(
            said.text.contains("could not fetch the package index"),
            "{args:?}:\n{}",
            said.text
        );
        assert!(
            !said.text.contains("this is a bug in the compiler"),
            "{args:?}:\n{}",
            said.text
        );
    }
    assert!(case.reports().is_empty());
}

#[test]
fn a_compiler_bug_never_edits_the_program() {
    let plant = "s/let twice = .*;/let twice = n; twice = 3;/";
    let case = Case::new("refusal-fix", CLEAN, plant);
    let said = case.wj(&["build", "p/main.wj", "-o", "out", "--check", "--fix"]);
    assert!(said.text.contains(&header("WJ0099")), "{}", said.text);
    assert_eq!(
        std::fs::read_to_string(case.main()).unwrap(),
        CLEAN,
        "`--fix` changed a program with nothing wrong in it"
    );
}

#[test]
fn the_raw_text_is_still_there_for_those_who_ask() {
    let case = Case::new("refusal-raw", CLEAN, WRONG_TYPE);
    for args in [
        &["build", "p/main.wj", "-o", "out", "--raw-errors"][..],
        &["build", "p/main.wj", "-o", "out", "--check", "--raw-errors"][..],
    ] {
        let said = case.wj(args);
        assert!(!said.ok);
        assert!(said.text.contains("E0308"), "{args:?}:\n{}", said.text);
    }
}

const WIDGET: &str = "pub struct Widget {\n    n: i64,\n}\nimpl Widget {\n    pub fn new(n: i64) -> Widget {\n        Widget { n }\n    }\n    pub fn size(&self) -> i64 {\n        self.n\n    }\n}\n";

/// A package that uses the Rust library `widget` beside it, of which it declares nothing.
fn with_a_library(name: &str, main: &str, edit: &str) -> Case {
    let case = Case::new(name, "", edit);
    for (file, text) in [
        ("p/wj.toml", "[package]\nname = \"p\"\nversion = \"0.1.0\"\n\n[dependencies]\nwidget = { path = \"../widget\" }\n"),
        ("p/src/main.wj", main),
        ("widget/Cargo.toml", "[package]\nname = \"widget\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
        ("widget/src/lib.rs", WIDGET),
    ] {
        let path = case.dir.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    std::fs::remove_file(case.main()).unwrap();
    case
}

const SURFACE: &str = "pub struct Widget {}\n\nimpl Widget {\n    pub fn new(n: i64) -> Widget\n    pub fn size(&self) -> i64\n}\n";

const USES_WIDGET: &str = "use widget::Widget\n\nfn double(n: int) -> int {\n    let twice = n * 2\n    twice\n}\n\nfn main() {\n    let w = Widget::new(\"three\")\n    println(\"${w.area()} ${double(4)}\")\n}\n";

#[test]
fn a_wrong_use_of_an_undeclared_library_item_is_not_the_compilers() {
    let case = with_a_library("refusal-library", USES_WIDGET, "");
    for args in [
        &["run", "--compiled", "p"][..],
        &["build", "p", "-o", "out"][..],
        &["build", "p", "-o", "out", "--check"][..],
    ] {
        let t = case.wj(args).text;
        assert!(t.contains(&header("WJ0003")), "{args:?}:\n{t}");
        assert!(t.contains(&header("WJ0015")), "{args:?}:\n{t}");
        assert!(!t.contains("WJ0099"), "{args:?} blames the compiler:\n{t}");
        for item in ["Widget::new", "Widget::area"] {
            let why = format!("has no declaration of `{item}` from the library `widget`");
            assert!(t.contains(&why), "{args:?}: no `{why}`:\n{t}");
        }
    }
    assert!(case.reports().is_empty());
}

#[test]
fn a_defect_in_a_program_that_uses_a_library_is_the_compilers() {
    let good = USES_WIDGET
        .replace("\"three\"", "3 as i64")
        .replace("area", "size");
    let ok = with_a_library("refusal-library-ok", &good, "").wj(&["run", "--compiled", "p"]);
    assert!(ok.ok, "{}", ok.text);
    let case = with_a_library("refusal-library-defect", &good, WRONG_TYPE);
    let t = case.wj(&["run", "--compiled", "p"]).text;
    assert!(t.contains(&header("WJ0099")), "{t}");
    assert!(!t.contains(&header("WJ0003")), "{t}");

    // a call the program did declare is the compiler's to get right
    let plant = "s/Widget::new(.*);/Widget::new();/";
    let case = with_a_library("refusal-library-declared", &good, plant);
    std::fs::create_dir_all(case.dir.join("p/rust")).unwrap();
    std::fs::write(case.dir.join("p/rust/widget.wji"), SURFACE).unwrap();
    let t = case.wj(&["run", "--compiled", "p"]).text;
    assert!(t.contains(&header("WJ0099")), "{t}");
    assert!(!t.contains("has no declaration of"), "{t}");
}

#[test]
fn a_generator_that_says_what_it_lacks_keeps_its_words() {
    let plant = "1i\\\ncompile_error!(\"missing boundary signature for `a::b`\");\n";
    let case = Case::new("refusal-missing", CLEAN, plant);
    for args in COMPILING {
        let t = case.wj(args).text;
        assert!(t.contains("WJ0098"), "{args:?}:\n{t}");
        assert!(!t.contains("WJ0099"), "{args:?}:\n{t}");
    }
}
