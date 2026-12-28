//! A fixed-size array (`[T; N]`) where a list (`Vec<T>`) is declared, and a list where an array is declared, is
//! WJ0003, decided by declarations on both sides (SPEC-TYP-005: the two are distinct types). `wj check` and
//! `wj run --interpret` used to accept `total(v.to_array())` with `fn total(v: Vec<f32>)` and run it, while the
//! compiled build refused it (rustc E0308): the engines now agree. A list literal still takes the type its slot
//! declares, a reference slot (`&[T]`, emitted as a slice) still takes an array, and a local bound to a list literal
//! still becomes the array of the struct field it is stored into (the Rust backend converts it).

use std::process::Command;

const WJ: &str = env!("CARGO_BIN_EXE_wj");

fn wj(args: &[&str], src: &str) -> (bool, String, std::path::PathBuf, tempfile::TempDir) {
    let tmp = tempfile::TempDir::new().unwrap();
    let f = tmp.path().join("main.wj");
    std::fs::write(&f, src).unwrap();
    let o = Command::new(WJ)
        .args(args)
        .arg(&f)
        .env("NO_COLOR", "1")
        .current_dir(tmp.path())
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    (o.status.success(), text, f, tmp)
}

/// Declarations every case shares: methods, an associated fn, fields and functions that take or give each type.
const DECLS: &str = "struct V {
    x: f32,
    y: f32,
}
impl V {
    fn pair(self) -> [f32; 2] {
        [self.x, self.y]
    }
    fn make() -> [f32; 2] {
        [1.0, 2.0]
    }
    fn sum(self, v: Vec<f32>) -> f32 {
        let mut t = 0.0
        for x in v {
            t += x
        }
        t
    }
}
struct Bag {
    items: Vec<f32>,
}
struct Fixed {
    cells: [f32; 2],
}
fn total(v: Vec<f32>) -> f32 {
    let mut t = 0.0
    for x in v {
        t += x
    }
    t
}
fn arr() -> [f32; 2] {
    [1.0, 2.0]
}
fn lst() -> Vec<f32> {
    [1.0, 2.0]
}
fn first(a: [f32; 2]) -> f32 {
    a[0]
}
";

const INTO_LIST: &str = "expected `Vec<f32>`, found `[f32; 2]`";
const INTO_ARRAY: &str = "expected `[f32; 2]`, found `Vec<f32>`";

/// (name, program after DECLS, the message the error must carry, what the interpreter prints once the fix is applied)
fn rejected() -> Vec<(
    &'static str,
    &'static str,
    &'static str,
    Option<&'static str>,
)> {
    vec![
        ("method result as argument", "fn main() {\n    let v = V { x: 1.0, y: 2.0 }\n    println(\"${total(v.pair())}\")\n}\n", INTO_LIST, Some("3")),
        ("array parameter as argument", "fn go(a: [f32; 2]) -> f32 {\n    total(a)\n}\nfn main() {\n    println(\"${go([1.0, 2.0])}\")\n}\n", INTO_LIST, Some("3")),
        ("annotated array as argument", "fn main() {\n    let a: [f32; 2] = [1.0, 2.0]\n    println(\"${total(a)}\")\n}\n", INTO_LIST, Some("3")),
        ("function result as argument", "fn main() {\n    println(\"${total(arr())}\")\n}\n", INTO_LIST, Some("3")),
        ("associated fn result as argument", "fn main() {\n    println(\"${total(V::make())}\")\n}\n", INTO_LIST, Some("3")),
        ("method argument", "fn main() {\n    let v = V { x: 1.0, y: 2.0 }\n    let a: [f32; 2] = [3.0, 4.0]\n    println(\"${v.sum(a)}\")\n}\n", INTO_LIST, Some("7")),
        ("struct field", "fn main() {\n    let a: [f32; 2] = [3.0, 4.0]\n    let b = Bag { items: a }\n    println(\"${b.items.len()}\")\n}\n", INTO_LIST, Some("2")),
        ("annotated let", "fn main() {\n    let a: [f32; 2] = [3.0, 4.0]\n    let v: Vec<f32> = a\n    println(\"${v.len()}\")\n}\n", INTO_LIST, Some("2")),
        ("tail return", "fn f(a: [f32; 2]) -> Vec<f32> {\n    a\n}\nfn main() {\n    println(\"${f([1.0, 2.0]).len()}\")\n}\n", INTO_LIST, Some("2")),
        ("early return", "fn f(a: [f32; 2], early: bool) -> Vec<f32> {\n    if early {\n        return a\n    }\n    [0.0]\n}\nfn main() {\n    println(\"${f([1.0, 2.0], true).len()}\")\n}\n", INTO_LIST, Some("2")),
        ("array field as argument", "fn main() {\n    let f = Fixed { cells: [1.0, 2.0] }\n    println(\"${total(f.cells)}\")\n}\n", INTO_LIST, Some("3")),
        ("field assignment", "fn main() {\n    let a: [f32; 2] = [3.0, 4.0]\n    let mut b = Bag { items: [1.0] }\n    b.items = a\n    println(\"${b.items.len()}\")\n}\n", INTO_LIST, Some("2")),
        ("list where an array is declared", "fn main() {\n    let v: Vec<f32> = [1.0, 2.0]\n    println(\"${first(v)}\")\n}\n", INTO_ARRAY, None),
        ("list result where an array is declared", "fn main() {\n    println(\"${first(lst())}\")\n}\n", INTO_ARRAY, None),
        ("list into an array field", "fn main() {\n    let v: Vec<f32> = lst()\n    let f = Fixed { cells: v }\n    println(\"${f.cells[0]}\")\n}\n", INTO_ARRAY, None),
        ("list assigned to an array field", "fn main() {\n    let v: Vec<f32> = [1.0, 2.0]\n    let mut f = Fixed { cells: [0.0, 0.0] }\n    f.cells = v\n    println(\"${f.cells[0]}\")\n}\n", INTO_ARRAY, None),
        ("array of other elements", "fn ints() -> [int; 2] {\n    [1, 2]\n}\nfn main() {\n    println(\"${total(ints())}\")\n}\n", "expected `Vec<f32>`, found `[int; 2]`", None),
    ]
}

#[test]
fn an_array_in_a_list_slot_and_a_list_in_an_array_slot_are_wj0003() {
    let mut problems = Vec::new();
    for (name, body, message, _) in rejected() {
        let (ok, out, _, _t) = wj(&["check"], &format!("{DECLS}{body}"));
        if ok || !out.contains("error[WJ0003]") || !out.contains(message) {
            problems.push(format!("{name}: not reported: {out}"));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn the_interpreter_reports_it_before_running() {
    let (ok, out, _, _t) = wj(
        &["run", "--interpret"],
        &format!("{DECLS}{}", rejected()[0].1),
    );
    assert!(
        !ok && out.contains("error[WJ0003]") && out.contains(INTO_LIST),
        "{out}"
    );
    assert!(
        !out.lines().any(|l| l.trim() == "3"),
        "the program must not run: {out}"
    );
}

/// The fix wraps the array in `Vec::from(..)` (only when the elements match); applied, the program checks clean and
/// runs. A list where an array is declared, and an array of other elements, get a hint and no fix.
#[test]
fn the_fix_makes_a_list_of_the_array_and_the_program_runs() {
    let mut problems = Vec::new();
    for (name, body, _, runs) in rejected() {
        let (_, _, f, _t) = wj(&["check", "--fix"], &format!("{DECLS}{body}"));
        let fixed = std::fs::read_to_string(&f).unwrap();
        let (ok, out) = {
            let o = Command::new(WJ)
                .args(["check"])
                .arg(&f)
                .env("NO_COLOR", "1")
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
        };
        match runs {
            Some(want) => {
                if !ok || !fixed.contains("Vec::from(") {
                    problems.push(format!(
                        "{name}: the fix did not leave a clean program: {out}\n{fixed}"
                    ));
                    continue;
                }
                let o = Command::new(WJ)
                    .args(["run", "--interpret"])
                    .arg(&f)
                    .env("NO_COLOR", "1")
                    .output()
                    .unwrap();
                let stdout = String::from_utf8_lossy(&o.stdout);
                if !o.status.success() || stdout.trim() != want {
                    problems.push(format!(
                        "{name}: the fixed program printed {stdout:?}, want {want:?}"
                    ));
                }
            }
            None if ok || fixed.contains("Vec::from(") => problems.push(format!(
                "{name}: must have no machine-applicable fix:\n{fixed}"
            )),
            None => {}
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn the_hint_names_the_conversion() {
    let (_, out, _, _t) = wj(&["check"], &format!("{DECLS}{}", rejected()[0].1));
    assert!(
        out.contains("`Vec::from(v.pair())` makes a list of its items")
            && out.contains("main.wj:44:22"),
        "{out}"
    );
}

#[test]
fn literals_matching_shapes_slices_and_conversions_are_accepted() {
    let body = "fn count<T>(v: Vec<T>) -> int {
    v.len() as int
}
fn main() {
    let a: [f32; 2] = [1.0, 2.0]
    let v: Vec<f32> = [1.0]
    let p = V { x: 1.0, y: 2.0 }
    let b = Bag { items: [1.0, 2.0] }
    let f = Fixed { cells: [3.0, 4.0] }
    // a local bound to a list literal stored into an array field: the Rust backend converts it
    let lit: Vec<f32> = [5.0, 6.0]
    let g = Fixed { cells: lit }
    let s = total([1.0, 2.0]) + first([1.0, 2.0]) + total(v) + first(a) + total(lst()) + first(arr())
    let c = total(Vec::from(p.pair())) + first(f.cells) + total(b.items) + first(g.cells)
    println(\"${s} ${c} ${count(lst())}\")
    let a: Vec<f32> = [5.0]
    println(\"${total(a)}\")
}
";
    let (ok, out, _, _t) = wj(&["check"], &format!("{DECLS}{body}"));
    assert!(ok && !out.contains("WJ0003"), "{out}");
    // A slice parameter is a reference slot, which an array fits. (`&[f32]` itself draws the ownership lint W0001.)
    let slice = "fn slice_first(v: &[f32]) -> f32 {
    v[0]
}
fn main() {
    let a: [f32; 2] = [1.0, 2.0]
    println(\"${slice_first(a)}\")
}
";
    let (_, out, _, _t) = wj(&["check"], &format!("{DECLS}{slice}"));
    assert!(!out.contains("WJ0003"), "{out}");
}

/// Only a list literal is converted when it is stored into an array field; the old `vec![..]` form stays a list.
#[test]
fn a_vec_macro_local_stored_into_an_array_field_is_wj0003() {
    let body = "fn main() {
    let v: Vec<f32> = vec![1.0, 2.0]
    let f = Fixed { cells: v }
    println(\"${f.cells[0]}\")
}
";
    let (ok, out, _, _t) = wj(&["check"], &format!("{DECLS}{body}"));
    assert!(
        !ok && out.contains("error[WJ0003]") && out.contains(INTO_ARRAY),
        "{out}"
    );
}
