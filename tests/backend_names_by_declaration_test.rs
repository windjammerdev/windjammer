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

//! The Go, JavaScript, TypeScript and WGSL backends decide by declaration, not by what a name looks like.
//!
//! Each program declares a name that a backend's target, runtime or std also knows. The oracle is the interpreter: the
//! built program prints what `wj run --interpret` prints.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};
use tempfile::TempDir;

const WJ: &str = env!("CARGO_BIN_EXE_wj");

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

fn wj_build(dir: &Path, target: &str, src: &str) -> Result<(), String> {
    let file = dir.join("p.wj");
    fs::write(&file, src).unwrap();
    let out = Command::new(WJ)
        .args(["build", "--no-cargo", "-t", target, "-o"])
        .arg(dir.join("out"))
        .arg(&file)
        .current_dir(dir)
        .output()
        .unwrap();
    if out.status.success() {
        Ok(())
    } else {
        Err(text(&out))
    }
}

fn interpret(dir: &Path, src: &str) -> Output {
    let file = dir.join("i.wj");
    fs::write(&file, src).unwrap();
    Command::new(WJ)
        .args(["run", "--interpret"])
        .arg(&file)
        .current_dir(dir)
        .output()
        .unwrap()
}

fn tool_missing(tool: &str) -> bool {
    let missing = Command::new(tool).arg("version").output().is_err();
    if missing {
        println!("CONFORMANCE-SKIP: {tool} not installed");
    }
    missing
}

/// `src` prints `expect` in the interpreter and built for Go, JavaScript and TypeScript.
fn same_everywhere(src: &str, expect: &str) {
    let tmp = TempDir::new().unwrap();
    let interpreted = interpret(tmp.path(), src);
    assert_eq!(
        String::from_utf8_lossy(&interpreted.stdout),
        expect,
        "interpreter: {}",
        text(&interpreted)
    );
    let mut failures = Vec::new();
    for (target, tool, args) in [
        ("go", "go", &["run", "."][..]),
        ("javascript", "node", &["main.mjs"][..]),
        (
            "typescript",
            "node",
            &["--experimental-strip-types", "--no-warnings", "main.ts"][..],
        ),
    ] {
        if tool_missing(tool) {
            continue;
        }
        let tmp = TempDir::new().unwrap();
        if let Err(e) = wj_build(tmp.path(), target, src) {
            failures.push(format!("{target}: not built: {e}"));
            continue;
        }
        let ran = Command::new(tool)
            .args(args)
            .current_dir(tmp.path().join("out"))
            .output()
            .unwrap();
        if !ran.status.success() || String::from_utf8_lossy(&ran.stdout) != expect {
            failures.push(format!("{target}: {}", text(&ran)));
        }
    }
    assert!(
        failures.is_empty(),
        "expected {expect:?}\n{}",
        failures.join("\n")
    );
}

fn generated(target: &str, file: &str, src: &str) -> Result<String, String> {
    let tmp = TempDir::new().unwrap();
    wj_build(tmp.path(), target, src)?;
    Ok(fs::read_to_string(tmp.path().join("out").join(file)).unwrap())
}

// ---------------------------------------------------------------------------------------------
// Names
// ---------------------------------------------------------------------------------------------

#[test]
fn a_reserved_word_with_an_underscore_beside_it_stays_another_name() {
    same_everywhere(
        r#"fn len(x: int) -> int { x + 1 }
fn len_(x: int) -> int { x + 100 }
fn delete(x: int) -> int { x + 2 }
fn delete_(x: int) -> int { x + 200 }
fn main() {
    let default = 1
    let default_ = 2
    println("${len(1)} ${len_(1)} ${delete(1)} ${delete_(1)} ${default} ${default_}")
}
"#,
        "2 101 3 201 1 2\n",
    );
}

/// The Go runtime declares `Option`, `Tuple2` and `wjRun`; `wj_main` and `wjt1` are names the backend makes up.
#[test]
fn a_program_may_declare_a_name_the_runtime_or_the_backend_uses() {
    same_everywhere(
        r#"struct Tuple2 { a: int }
enum Option { Nope, Yep }
fn pick(b: bool) -> Option { if b { Option::Yep } else { Option::Nope } }
fn wjRun() -> int { 5 }
fn u_wjRun() -> int { 4 }
fn wj_main() -> int { 7 }
fn u_wj_main() -> int { 8 }
fn main_() -> int { 6 }
fn main() {
    let wjt1 = Tuple2 { a: 3 }
    match pick(true) {
        Option::Yep => println("yep"),
        Option::Nope => println("nope"),
    }
    println("${wjt1.a} ${wjRun()} ${u_wjRun()} ${wj_main()} ${u_wj_main()} ${main_()}")
}
"#,
        "yep\n3 5 4 7 8 6\n",
    );
}

/// `Ordering` is a type of the Go runtime: a program that declares none means that one, a program that declares its own means its own.
#[test]
fn a_programs_own_ordering_is_not_the_one_a_comparison_returns() {
    same_everywhere("fn main() {\n    let mut xs = vec![3, 1, 2]\n    xs.sort_by(|a, b| b.cmp(a))\n    println(\"{:?} {:?}\", xs, 1.cmp(&2))\n}\n", "[3, 2, 1] Less\n");
    same_everywhere(
        r#"enum Ordering { First, Last }
struct Char { code: int }
fn place(o: Ordering) -> string {
    match o {
        Ordering::First => "first",
        Ordering::Last => "last",
    }
}
fn number(c: Char) -> int { c.code }
fn main() {
    println("${place(Ordering::First)} ${place(Ordering::Last)} ${number(Char { code: 65 })} ${'x'}")
}
"#,
        "first last 65 x\n",
    );
}

#[test]
fn a_field_or_method_may_be_called_like_a_javascript_word_or_class_member() {
    same_everywhere(
        r#"struct Words { default: int, this: int, var: int, constructor: int, constructor_: int, __proto__: int }
struct Machine { v: int }
impl Machine {
    fn constructor(self) -> int { self.v + 1 }
    fn constructor_(self) -> int { self.v + 2 }
    fn prototype() -> int { 5 }
}
fn main() {
    let w = Words { default: 1, this: 2, var: 3, constructor: 4, constructor_: 5, __proto__: 6 }
    println("${w.default} ${w.this} ${w.var} ${w.constructor} ${w.constructor_} ${w.__proto__}")
    let m = Machine { v: 1 }
    println("${m.constructor()} ${m.constructor_()} ${Machine::prototype()}")
}
"#,
        "1 2 3 4 5 6\n2 3 5\n",
    );
}

// ---------------------------------------------------------------------------------------------
// The entry point
// ---------------------------------------------------------------------------------------------

#[test]
fn the_program_starts_at_its_root_main() {
    same_everywhere(
        r#"struct App { v: int }
impl App { fn main(self) { println("app ${self.v}") } }
fn apply(f: fn(), go: bool) { if go { f() } }
fn main() {
    let a = App { v: 2 }
    a.main()
    apply(main, false)
    if a.v > 2 { main() }
}
"#,
        "app 2\n",
    );
}

/// A library whose module happens to have a function `main` has no entry point: the interpreter says so, and no target runs it.
#[test]
fn a_main_inside_a_module_is_not_the_entry_point() {
    let src =
        "mod tools {\n    pub fn main() { println(\"nested\") }\n}\npub fn helper() -> int { 1 }\n";
    let tmp = TempDir::new().unwrap();
    let interpreted = interpret(tmp.path(), src);
    assert!(
        !interpreted.status.success() && text(&interpreted).contains("No main() function found"),
        "{}",
        text(&interpreted)
    );
    let go = generated("go", "main.go", src).unwrap();
    assert!(
        !go.contains("func main()") && !go.contains("wjRun("),
        "{go}"
    );
    for (target, file) in [("javascript", "main.mjs"), ("typescript", "main.ts")] {
        let js = generated(target, file, src).unwrap();
        assert!(!js.contains("$run("), "{js}");
    }
}

// ---------------------------------------------------------------------------------------------
// Std methods by their declaration
// ---------------------------------------------------------------------------------------------

/// A type prints itself through the method that is std's display method (ADR-0015): on a struct, on an enum, from a trait, and
/// beside a field of that name.
#[test]
fn a_type_prints_through_its_own_display_method() {
    same_everywhere(
        r#"use std::fmt::Display
struct P { v: int, to_string: int }
impl P { fn to_string(self) -> string { "P${self.v}" } }
enum C { R, G(int) }
impl Display for C {
    fn to_string(self) -> string {
        match self {
            C::R => "r",
            C::G(n) => "g${n}",
        }
    }
}
fn main() {
    let p = P { v: 1, to_string: 2 }
    let c = C::G(3)
    println("${p} ${p.to_string} ${c} [${C::R:>3}]")
}
"#,
        "P1 2 g3 [  r]\n",
    );
}

/// An associated function and a method with an argument are not that method, whatever they are called: printing the value is
/// refused. JavaScript used to build a program that failed when it ran, Go one that did not compile.
#[test]
fn another_function_called_to_string_does_not_print_the_type() {
    for own in [
        "fn to_string(prefix: string) -> string { prefix }",
        "fn to_string(self, base: int) -> int { self.v + base }",
    ] {
        let src = format!("struct P {{ v: int }}\nimpl P {{ {own} }}\nfn main() {{ let p = P {{ v: 1 }}\n println(\"${{p}}\") }}\n");
        for target in ["go", "javascript", "typescript"] {
            let refused = generated(target, "main", &src).expect_err(own);
            assert!(
                refused.contains("WJ0209") && refused.contains("Display of `P`"),
                "{target}: {refused}"
            );
        }
    }
}

/// `iter_mut` of a list is declared to yield `&mut` elements, so the loop writes the list. A program's own `iter_mut` is an
/// ordinary method that returns a list.
#[test]
fn a_loop_writes_the_elements_of_a_call_declared_to_yield_places() {
    same_everywhere(
        r#"struct Counter { hits: int }
struct Bag { v: Vec<int> }
impl Bag { fn iter_mut(self) -> Vec<int> { [7, 8] } }
fn main() {
    let mut v = [1, 2, 3]
    for mut x in v.iter_mut() { *x = *x + 10 }
    println("${v:?}")
    let mut cs = [Counter { hits: 1 }]
    for mut c in cs.iter_mut() { c.hits = 5 }
    println("${cs[0].hits}")
    let b = Bag { v: [1] }
    for x in b.iter_mut() { println("${x} ${b.v.len()}") }
}
"#,
        "[11, 12, 13]\n5\n7 1\n8 1\n",
    );
}

// ---------------------------------------------------------------------------------------------
// WGSL
// ---------------------------------------------------------------------------------------------

/// The WGSL built from `src`, accepted by a WGSL parser and validator that is not ours.
fn wgsl(src: &str) -> Result<String, String> {
    let out = generated("wgsl", "p.wgsl", src)?;
    let module = naga::front::wgsl::parse_str(&out)
        .unwrap_or_else(|e| panic!("{}\n{out}", e.emit_to_string(&out)));
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .unwrap_or_else(|e| panic!("{e:?}\n{out}"));
    Ok(out)
}

/// `struct sampler` is the program's struct, laid out and built like the same struct under another name.
#[test]
fn a_struct_called_like_a_wgsl_type_is_the_programs_own() {
    let src = |name: &str| {
        format!(
            "struct {name} {{ x: float }}\nstruct {name}_ {{ y: uint }}\nstruct Holder {{ a: float, s: {name}, t: {name}_ }}\n\
             fn read(r: {name}) -> float {{ r.x }}\n"
        )
    };
    let own = wgsl(&src("sampler")).unwrap();
    assert_eq!(
        own.replace("sampler_", "Reading"),
        wgsl(&src("Reading")).unwrap()
    );
    // without a declaration the word is the shading language's opaque handle
    let handle = wgsl("fn pick(s: sampler, v: float) -> float { v }\n").unwrap();
    assert!(handle.contains("fn pick(s: sampler, v: f32)"), "{handle}");
}

/// The scalar types may be written the Windjammer way or the WGSL way: same types, same layout.
#[test]
fn a_wgsl_scalar_word_is_that_scalar() {
    let src = |f: &str, u: &str| {
        format!("struct P {{ a: {f}, b: {u}, at: vec3<{f}>, cell: vec2<{u}>, m: mat4x4<{f}> }}\n")
    };
    let wgsl_words = wgsl(&src("f32", "u32")).unwrap();
    assert_eq!(wgsl_words, wgsl(&src("float", "uint")).unwrap());
    assert!(
        wgsl_words.contains("_pad0: f32") && wgsl_words.contains("at: vec3<f32>"),
        "{wgsl_words}"
    );
}

/// A misspelled access mode used to become a read-only buffer, a misspelled `workgroup_size` a shader without one.
#[test]
fn an_unknown_word_in_a_gpu_decorator_is_refused() {
    let storage = |access: &str| {
        wgsl(&format!(
            "@group(0) @binding(1) @storage({access})\nextern let data: array<uint>;\n"
        ))
    };
    assert!(storage("read").unwrap().contains("var<storage, read> data"));
    assert!(storage("read_write")
        .unwrap()
        .contains("var<storage, read_write> data"));
    for word in ["readwrite", "write", "Read"] {
        let refused = storage(word).expect_err(word);
        assert!(
            refused.contains(&format!("`{word}` is not an access mode")),
            "{refused}"
        );
    }
    let compute = |args: &str| wgsl(&format!("@compute({args})\nfn step() {{ let x = 1.5; }}\n"));
    assert!(compute("workgroup_size = [8, 4]")
        .unwrap()
        .contains("@compute @workgroup_size(8, 4)\n"));
    for (args, why) in [
        ("workgroups = [8, 8, 1]", "not `workgroups`"),
        ("workgroup_size = [1, 2, 3, 4]", "one to three sizes"),
        ("workgroup_size = 8", "one to three sizes"),
    ] {
        let refused = compute(args).expect_err(args);
        assert!(refused.contains(why), "{refused}");
    }
}
