#![cfg(any(
    not(any(
        feature = "parser_tests",
        feature = "analyzer_tests",
        feature = "codegen_tests",
        feature = "interpreter_tests",
        feature = "conformance_tests",
        feature = "integration_tests",
    )),
    feature = "codegen_tests",
))]

//! The text type has one form in the compiler, `Type::String`. Whatever reads a type (the parser, the scan of the runtime,
//! the metadata reader, the target of an `impl`) builds that form, so a type *named* `String` later on is one that the
//! program declares.

#[path = "common/scratch.rs"]
mod scratch;
#[path = "common/test_utils.rs"]
mod test_utils;

use scratch::Scratch;
use std::process::Command;
use windjammer::analyzer::{FunctionSignature, SignatureRegistry};
use windjammer::metadata::ModuleMetadata;
use windjammer::parser::{Item, Parser, Type};

const WJ: &str = env!("CARGO_BIN_EXE_wj");

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).replace("\r\n", "\n")
}

fn wj(dir: &Scratch, args: &[&str]) -> String {
    let out = Command::new(WJ)
        .args(args)
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "wj {args:?}: {}{}",
        text(&out.stdout),
        text(&out.stderr)
    );
    text(&out.stdout)
}

/// The program prints `expected` both compiled and interpreted.
fn agree(name: &str, src: &str, expected: &str) {
    let dir = Scratch::new(&format!("textform-{name}"));
    std::fs::write(dir.join("main.wj"), src).unwrap();
    wj(
        &dir,
        &["build", "--no-cargo", "--no-lint", "-o", "out", "main.wj"],
    );
    let main = dir.join("out").join("main.rs");
    let rust = std::fs::read_to_string(&main).unwrap();
    let bin = dir.join(format!("main_bin{}", std::env::consts::EXE_SUFFIX));
    let rustc = Command::new("rustc")
        .args(["--edition", "2021", "-A", "warnings", "-o"])
        .arg(&bin)
        .arg(&main)
        .output()
        .unwrap();
    assert!(
        rustc.status.success(),
        "{name}: rustc: {}\n{rust}",
        text(&rustc.stderr)
    );
    let compiled = Command::new(&bin).output().unwrap();
    assert_eq!(text(&compiled.stdout), expected, "{name}: compiled\n{rust}");
    let interpreted = wj(&dir, &["run", "--interpret", "--no-lint", "main.wj"]);
    assert_eq!(interpreted, expected, "{name}: interpreted");
}

/// `list[0]` of text is read with `.to_string()`; an element of the program's own `String` is copied as that type.
#[test]
fn a_list_of_a_program_type_named_string_holds_that_type() {
    let src = r#"struct String { n: int }

impl String {
    fn new(n: int) -> Self { Self { n: n } }
    fn get(self) -> int { self.n }
}

fn main() {
    let list = [String::new(1), String::new(2)]
    let one = list[0]
    let mut sum = 0
    for s in list { sum = sum + s.get() }
    println("${one.get()} ${sum}")
}
"#;
    agree("own-list", src, "1 3\n");
}

/// Methods of an `impl` for the text type have a `self` of that type: the text methods are found on it.
#[test]
fn self_of_an_impl_for_string_is_the_text_type() {
    let src = r#"trait Measure {
    fn doubled(&self) -> string
    fn has(&self, part: string) -> bool
    fn first_word(&self) -> string
}

impl Measure for string {
    fn doubled(self) -> string {
        let t = self.trim().to_string()
        "${t}${t}"
    }
    fn has(self, part: string) -> bool { self.trim().contains(part) }
    fn first_word(self) -> string {
        for w in self.split(" ") { return w.to_string() }
        self.clone()
    }
}

fn main() {
    let s = "ab c "
    println("${s.to_string().doubled()} ${s.to_string().has("b")} ${s.to_string().first_word()}")
}
"#;
    agree("impl-for-string", src, "ab cab c true ab\n");
}

fn extern_types(src: &str) -> Vec<Type> {
    let tokens = windjammer::lexer::Lexer::new(src).tokenize_with_locations();
    let program = Parser::new(tokens).parse().expect("parses");
    let Some(Item::Function { decl, .. }) = program.items.first() else {
        panic!("one extern fn")
    };
    assert!(decl.is_extern);
    let params = decl.parameters.iter().map(|p| p.type_.clone());
    params.chain(decl.return_type.clone()).collect()
}

#[test]
fn an_extern_signature_builds_the_text_type() {
    let types = extern_types(
        "extern fn tag(a: String, b: string, c: Vec<String>, d: &String, e: str) -> Option<String>\n",
    );
    let boxed = |t: Type| Box::new(t);
    assert_eq!(
        types,
        [
            Type::String,
            Type::String,
            Type::Vec(boxed(Type::String)),
            Type::Reference(boxed(Type::String)),
            // Rust's `str` is another type: it is passed as a pointer and a length
            Type::Custom("str".into()),
            Type::Option(boxed(Type::String)),
        ]
    );
}

/// `String` in an extern signature declares that the text is handed over, `string` leaves that to the compiler: a wrapper
/// that forwards its own text keeps it owned for the one and may borrow it for the other.
#[test]
fn an_extern_signature_declares_who_owns_the_text() {
    for (spelled, formal) in [("String", "text: String"), ("string", "text: &str")] {
        let dir = Scratch::new(&format!("textform-extern-{spelled}"));
        std::fs::write(
            dir.join("draw.wj"),
            format!("extern fn host_draw(text: {spelled}, x: f32)\n\npub fn draw(text: string, x: f32) {{\n    host_draw(text, x)\n}}\n"),
        )
        .unwrap();
        std::fs::write(
            dir.join("main.wj"),
            "mod draw\n\nfn main() {\n    let label = \"n: ${42}\"\n    draw::draw(label, 1.0)\n}\n",
        )
        .unwrap();
        wj(
            &dir,
            &["build", "--no-cargo", "--no-lint", "-o", "out", "."],
        );
        let rust = std::fs::read_to_string(dir.join("out").join("draw.rs")).unwrap();
        assert!(
            rust.contains(&format!("pub fn draw({formal}, x: f32)")),
            "{spelled}:\n{rust}"
        );
    }
}

#[test]
fn metadata_reads_every_spelling_as_the_text_type() {
    for written in [
        "String",
        "string",
        "Custom(\"string\")",
        "Custom(\"String\")",
    ] {
        assert_eq!(
            ModuleMetadata::deserialize_type(written),
            Some(Type::String),
            "{written}"
        );
        assert_eq!(
            ModuleMetadata::deserialize_type(&format!("Vec(Reference({written}))")),
            Some(Type::Vec(Box::new(Type::Reference(Box::new(Type::String))))),
            "{written}"
        );
    }
}

fn returning(ret: Type) -> FunctionSignature {
    FunctionSignature {
        name: "f".into(),
        return_type: Some(ret),
        ..Default::default()
    }
}

/// Everything std publishes, scanned from the runtime or read from its metadata, is in the one form, and the check that
/// says so sees the other form at any depth.
#[test]
fn no_std_signature_names_the_text_type() {
    let mut runtime = SignatureRegistry::empty();
    windjammer::stdlib_scanner::populate_runtime_signatures(&mut runtime).unwrap();
    for (read, floor) in [(SignatureRegistry::stdlib(), 200), (&runtime, 500)] {
        assert!(read.signatures.len() > floor, "{}", read.signatures.len());
        let named: Vec<&String> = read
            .signatures
            .iter()
            .filter(|(_, sig)| sig.names_the_text_type())
            .map(|(name, _)| name)
            .collect();
        assert!(named.is_empty(), "{named:?}");
    }

    for spelled in ["string", "String"] {
        let named = Type::Custom(spelled.into());
        assert!(returning(named.clone()).names_the_text_type());
        assert!(
            returning(Type::Option(Box::new(Type::Vec(Box::new(named))))).names_the_text_type()
        );
    }
    assert!(!returning(Type::Vec(Box::new(Type::String))).names_the_text_type());
    assert!(!returning(Type::Custom("StringBuilder".into())).names_the_text_type());
}

/// A signature with the old form never gets past the registry in a build with debug assertions.
#[test]
#[cfg(debug_assertions)]
#[should_panic(expected = "spells `string` as a named type")]
fn the_registry_refuses_a_named_text_type() {
    SignatureRegistry::empty().add_function("f".into(), returning(Type::Custom("String".into())));
}
