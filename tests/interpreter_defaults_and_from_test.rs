//! `Default` and `From` in the interpreter go by the declaration a type's name means, not by its spelling: the program's
//! own `struct HashSet` is no std set, a renamed import is the type it names, and the `From` impl of a call is the one
//! whose declared source type the value has. Compared with the compiled program wherever it builds.

use std::process::Command;
use windjammer::typing::core_surface::CoreSurface;

fn run(flags: &[&str], src: &str) -> (Option<i32>, String, String) {
    let dir = tempfile::TempDir::new().unwrap();
    let file = dir.path().join("main.wj");
    std::fs::write(&file, src).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_wj"))
        .arg("run")
        .args(flags)
        .arg(&file)
        .current_dir(dir.path())
        .output()
        .unwrap();
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (out.status.code(), text(&out.stdout), text(&out.stderr))
}

const INTERPRETED: [&[&str]; 2] = [&["--interpret"], &["--interpret", "--engine", "walker"]];

fn assert_prints(modes: &[&[&str]], src: &str, want: &str) {
    for flags in modes {
        let (code, out, err) = run(flags, src);
        assert_eq!(
            (code, out.as_str()),
            (Some(0), want),
            "{flags:?}: {err}\n{src}"
        );
    }
}

fn assert_all_engines_print(src: &str, want: &str) {
    assert_prints(&INTERPRETED, src, want);
    assert_prints(&[&["--compiled"]], src, want);
}

/// The std types whose values start from a declared `new()` without arguments, and `Option`.
fn core_types_with_a_default() -> Vec<String> {
    let surface = CoreSurface::parse();
    let starts_empty = |ty: &String| {
        surface
            .declared_static(ty, "new")
            .is_some_and(|(_, _, params, _)| params.is_empty())
    };
    let mut names: Vec<String> = surface
        .declared_traits()
        .into_iter()
        .map(|t| t.name)
        .filter(starts_empty)
        .collect();
    names.push("Option".to_string());
    assert!(names.len() >= 8, "{names:?}");
    names
}

#[test]
fn a_program_type_with_a_std_name_has_its_own_default() {
    for name in core_types_with_a_default() {
        if name == "String" {
            continue; // `String` in a type is std's string (W0010)
        }
        let src = format!(
            "@derive(Default, Debug, Clone)\nstruct {name} {{\n    n: int,\n}}\n\n@derive(Default, Debug)\nstruct Outer {{\n    inner: {name},\n}}\n\n\
             fn main() {{\n    println(\"${{Outer::default():?}} ${{{name}::default():?}}\")\n}}\n"
        );
        assert_prints(
            &INTERPRETED,
            &src,
            &format!("Outer {{ inner: {name} {{ n: 0 }} }} {name} {{ n: 0 }}\n"),
        );
    }
}

#[test]
fn an_own_enum_called_option_has_its_own_default() {
    let src = r#"@derive(Debug, Clone, PartialEq)
enum Option {
    On,
    Off,
}

impl Default for Option {
    fn default() -> Option {
        Option::Off
    }
}

@derive(Debug, Default)
struct Switch {
    state: Option,
}

fn main() {
    println("${Switch::default().state:?}")
}
"#;
    assert_all_engines_print(src, "Off\n");
}

/// `mem::take` leaves the default of the value's own type behind.
#[test]
fn taking_an_enum_leaves_its_own_default() {
    for name in ["Option", "Mode"] {
        let src = format!(
            "enum {name} {{\n    On,\n    Off,\n}}\n\nimpl Default for {name} {{\n    fn default() -> {name} {{\n        {name}::Off\n    }}\n}}\n\n\
             struct Switch {{\n    state: {name},\n}}\n\nfn main() {{\n    let mut s = Switch {{ state: {name}::On }}\n    let old = std::mem::take(&mut s.state)\n    \
             println(\"${{old:?}} ${{s.state:?}}\")\n}}\n"
        );
        assert_prints(&INTERPRETED, &src, "On Off\n");
    }
    let std_option = "fn main() {\n    let mut x: Option<int> = Some(3)\n    let old = std::mem::take(&mut x)\n    println(\"${old:?} ${x:?}\")\n}\n";
    assert_prints(&INTERPRETED, std_option, "Some(3) None\n");
}

#[test]
fn a_field_of_every_std_type_starts_as_compiled() {
    let src = r#"use std::collections::BTreeMap as Table
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque}

type Score = int
type Names = Vec<string>

@derive(Default, Debug)
struct All {
    table: Table<string, int>,
    ordered: BTreeSet<int>,
    map: HashMap<string, int>,
    set: HashSet<int>,
    path: std::collections::BTreeMap<int, int>,
    queue: VecDeque<int>,
    list: Vec<int>,
    maybe: Option<int>,
    text: string,
    letter: char,
    pair: (int, bool),
    three: [int; 3],
    grid: [[bool; 2]; 2],
    score: Score,
    names: Names,
    small: u8,
    ratio: f32,
}

fn main() {
    let all = All::default()
    println("${all:?}")
    println("${all.three[2]}")
}
"#;
    let want = "All { table: {}, ordered: {}, map: {}, set: {}, path: {}, queue: [], list: [], maybe: None, text: \"\", letter: '\\0', \
                pair: (0, false), three: [0, 0, 0], grid: [[false, false], [false, false]], score: 0, names: [], small: 0, ratio: 0.0 }\n0\n";
    assert_all_engines_print(src, want);
}

/// Two modules declare a `Point`: a field's type is the one its struct's module sees, wherever the default is asked for.
#[test]
fn a_default_reads_type_names_in_the_module_that_wrote_them() {
    let src = r#"mod shapes {
    @derive(Default, Debug)
    pub struct Point {
        pub in_shapes: int,
    }

    @derive(Default, Debug)
    pub struct Line {
        pub from: Point,
    }

    pub fn direct() -> Point {
        Point::default()
    }

    pub fn like<T: Default>(x: T) -> T {
        T::default()
    }
}

@derive(Default, Debug)
struct Point {
    in_root: int,
}

fn main() {
    println("${shapes::Line::default():?} ${shapes::direct():?}")
    println("${shapes::like(Point { in_root: 3 }):?} ${Point::default():?}")
}
"#;
    assert_all_engines_print(
        src,
        "Line { from: Point { in_shapes: 0 } } Point { in_shapes: 0 }\nPoint { in_root: 0 } Point { in_root: 0 }\n",
    );
}

/// One module has its own `HashSet`, another imports std's.
#[test]
fn an_import_of_a_std_type_wins_in_the_module_that_has_it() {
    let src = r#"mod own {
    @derive(Default, Debug)
    pub struct HashSet {
        pub n: int,
    }

    @derive(Default, Debug)
    pub struct Holder {
        pub set: HashSet,
    }
}

mod imported {
    use std::collections::HashSet

    @derive(Default, Debug)
    pub struct Holder {
        pub set: HashSet<int>,
    }
}

fn main() {
    println("${own::Holder::default():?} ${imported::Holder::default():?}")
}
"#;
    assert_prints(
        &INTERPRETED,
        src,
        "Holder { set: HashSet { n: 0 } } Holder { set: {} }\n",
    );
}

/// A source type and an expression of it.
const SOURCES: &[(&str, &str)] = &[
    ("int", "n"),
    ("u8", "7u8"),
    ("float", "1.5"),
    ("bool", "true"),
    ("char", "'c'"),
    ("string", "\"text\""),
    ("Point", "Point { x: 1 }"),
    ("Side", "Side::Left"),
    ("Vec<int>", "ints"),
    ("Vec<string>", "names"),
    ("Vec<Point>", "points"),
    ("Vec<Side>", "sides"),
    ("Vec<Vec<int>>", "nested"),
    ("Option<int>", "some_int"),
    ("Option<string>", "some_name"),
    ("Result<int, string>", "ok_int"),
    ("Result<string, int>", "ok_name"),
    ("(int, int)", "two"),
    ("(int, int, int)", "three"),
    ("(int, string)", "int_and_name"),
    ("HashMap<string, int>", "hash_map"),
    ("HashMap<int, string>", "hash_map_by_int"),
    ("BTreeMap<string, int>", "tree_map"),
    ("Unique<int>", "hash_set"),
    ("Unique<string>", "hash_set_of_names"),
    ("BTreeSet<int>", "tree_set"),
];

/// Every impl in one program, in the listed order or reversed: the first impl must not win for being first.
fn from_program(reversed: bool) -> (String, String) {
    let mut impls: Vec<String> = SOURCES
        .iter()
        .map(|(ty, _)| format!("impl From<{ty}> for Seen {{\n    fn from(v: {ty}) -> Seen {{\n        Seen {{ by: \"{ty}\" }}\n    }}\n}}\n"))
        .collect();
    if reversed {
        impls.reverse();
    }
    let calls: String = SOURCES
        .iter()
        .map(|(_, value)| format!("    println(\"${{Seen::from({value}).by}}\")\n"))
        .collect();
    let src = format!(
        r#"use std::collections::HashSet as Unique
use std::collections::{{BTreeMap, BTreeSet, HashMap}}

struct Point {{
    x: int,
}}

enum Side {{
    Left,
    Right,
}}

struct Seen {{
    by: string,
}}

{}
fn main() {{
    let n: int = 5
    let ints: Vec<int> = [1, 2]
    let names: Vec<string> = ["a"]
    let points: Vec<Point> = [Point {{ x: 1 }}]
    let sides: Vec<Side> = [Side::Right]
    let nested: Vec<Vec<int>> = [[1], [2]]
    let some_int: Option<int> = Some(1)
    let some_name: Option<string> = Some("a")
    let ok_int: Result<int, string> = Ok(1)
    let ok_name: Result<string, int> = Ok("a")
    let two: (int, int) = (5, 5)
    let three: (int, int, int) = (5, 5, 5)
    let name: string = "a"
    let int_and_name: (int, string) = (5, name)
    let mut hash_map: HashMap<string, int> = HashMap::new()
    hash_map.insert("a", 1)
    let mut hash_map_by_int: HashMap<int, string> = HashMap::new()
    hash_map_by_int.insert(1, "a")
    let mut tree_map: BTreeMap<string, int> = BTreeMap::new()
    tree_map.insert("a", 1)
    let mut hash_set: Unique<int> = Unique::new()
    hash_set.insert(1)
    let mut hash_set_of_names: Unique<string> = Unique::new()
    hash_set_of_names.insert("a")
    let mut tree_set: BTreeSet<int> = BTreeSet::new()
    tree_set.insert(1)
{calls}}}
"#,
        impls.join("\n")
    );
    (
        src,
        SOURCES.iter().map(|(ty, _)| format!("{ty}\n")).collect(),
    )
}

#[test]
fn from_picks_the_impl_whose_source_type_the_value_has() {
    for reversed in [false, true] {
        let (src, want) = from_program(reversed);
        assert_all_engines_print(&src, &want);
    }
}

/// The impl of an operator is chosen the same way (`Mul<float>` beside `Mul<Vec<float>>`).
#[test]
fn an_operator_picks_the_impl_whose_right_side_the_value_has() {
    let src = r#"struct Scale {
    k: float,
}

impl Mul<Vec<float>> for Scale {
    type Output = float
    fn mul(self, many: Vec<float>) -> float {
        many.len() as float * self.k
    }
}

impl Mul<(float, float)> for Scale {
    type Output = float
    fn mul(self, two: (float, float)) -> float {
        (two.0 + two.1) * self.k
    }
}

fn main() {
    let list: Vec<float> = [1.0, 1.0, 1.0]
    println("${Scale { k: 2.0 } * list}")
    println("${Scale { k: 2.0 } * (5.0, 6.0)}")
}
"#;
    assert_all_engines_print(src, "6\n22\n");
}

/// A `use` inside a function body: the program's own `format` still hides the built-in one, in the body and after it.
#[test]
fn an_own_function_hides_the_built_in_one_inside_a_body_with_a_use() {
    let src = r#"fn format(x: int) -> string {
    "own ${x}"
}

fn main() {
    use std::math
    println(format(3))
    println("${math::sqrt(4.0)}")
}
"#;
    assert_all_engines_print(src, "own 3\n2\n");
}

/// A glob import brings the program's type to the module that wrote it, at file level and in a function body alike, so
/// the program's `HashMap` decides `Default` and JSON decoding there, not std's.
#[test]
fn a_glob_import_brings_a_program_type_with_a_std_name_at_every_use_position() {
    let shapes = "mod shapes {\n    @derive(Debug, Clone, Default)\n    pub struct HashMap { pub n: int }\n}\n";
    // file level
    let top = format!(
        "{shapes}use shapes::*\n\nfn main() {{\n    let m = HashMap::default()\n    println(\"top ${{m:?}}\")\n}}\n"
    );
    assert_all_engines_print(&top, "top HashMap { n: 0 }\n");
    // a field of a struct of another module that globs the type in
    let field = format!(
        "{shapes}mod user {{\n    use shapes::*\n    @derive(Debug, Default)\n    pub struct S {{ pub m: HashMap }}\n}}\n\n\
         fn main() {{\n    println(\"${{user::S::default():?}}\")\n}}\n"
    );
    assert_all_engines_print(&field, "S { m: HashMap { n: 0 } }\n");
    // a function body, beside the file-level glob
    let both = format!(
        "{shapes}fn body() {{\n    use shapes::*\n    let m = HashMap::default()\n    println(\"body ${{m:?}}\")\n}}\n\n\
         use shapes::*\n\nfn main() {{\n    let m = HashMap::default()\n    println(\"top ${{m:?}}\")\n    body()\n}}\n"
    );
    assert_all_engines_print(&both, "top HashMap { n: 0 }\nbody HashMap { n: 0 }\n");
    // a function body alone
    let body = format!(
        "{shapes}fn main() {{\n    use shapes::*\n    let m = HashMap::default()\n    println(\"body ${{m:?}}\")\n}}\n"
    );
    assert_all_engines_print(&body, "body HashMap { n: 0 }\n");
}

/// JSON decoding of a field whose type came in through a glob import is the program's type.
#[test]
fn json_decodes_a_glob_imported_program_type_with_a_std_name() {
    let src = r#"mod shapes {
    @derive(Debug, Clone)
    pub struct HashMap { pub n: int }
}

use shapes::*
use std::json

@derive(Debug, Clone)
struct S { m: HashMap }

fn main() {
    match json.parse_string::<S>("{\"m\":{\"n\":1}}") {
        Ok(s) => println("${s.m:?}"),
        Err(e) => println("err ${e}"),
    }
}
"#;
    assert_all_engines_print(src, "HashMap { n: 1 }\n");
}

/// JSON decoding inside a function body whose `use` is a glob: the decoded type is the program's.
#[test]
fn json_decodes_a_body_glob_imported_program_type_with_a_std_name() {
    let src = r#"mod shapes {
    @derive(Debug, Clone)
    pub struct HashMap { pub n: int }
}

use std::json

fn main() {
    use shapes::*
    match json.parse_string::<HashMap>("{\"n\":1}") {
        Ok(m) => println("${m:?}"),
        Err(e) => println("err ${e}"),
    }
}
"#;
    assert_all_engines_print(src, "HashMap { n: 1 }\n");
}
