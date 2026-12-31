//! The typed IR, part 1 (docs in src/typing/MODULE.md): how many expressions of the conformance corpus have no static
//! type (`ValueType::Opaque`) may only fall. The recorded counts are in `tests/golden/ir_opaque_exprs.txt` (the
//! scorecard row `ir_opaque_exprs` reads the first one); `UPDATE_GOLDEN=1` records lower ones and refuses higher ones.
//! The typed IR is shadow only, so this gate and the examples below are what holds it to its types.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use windjammer::ir::typed::{type_module, TypedModule};
use windjammer::lexer::Lexer;
use windjammer::parser::Parser;
use windjammer::typing::typed_body::{TypedExpr, Use};
use windjammer::typing::value_type::{Core, ValueType, Why, Width};

const BASELINE: &str = "tests/golden/ir_opaque_exprs.txt";

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn typed(source: &str) -> TypedModule {
    // The conformance runner writes a seed here.
    let source = source.replace("__SEED__", "1");
    let mut parser = Parser::new(Lexer::new(&source).tokenize_with_locations());
    let program = parser.parse().expect("the program parses");
    type_module(&program).expect("the program is analyzed")
}

fn corpus() -> Vec<(String, TypedModule)> {
    let dir = root().join("tests/conformance_programs");
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "wj"))
        .collect();
    files.sort();
    assert!(
        files.len() > 100,
        "the conformance corpus is there: {} programs",
        files.len()
    );
    files
        .iter()
        .map(|p| {
            (
                p.file_name().unwrap().to_string_lossy().into_owned(),
                typed(&std::fs::read_to_string(p).unwrap()),
            )
        })
        .collect()
}

/// `ir_opaque_exprs` (the total), one line per reason, and `expressions` (how many were typed at all).
fn counts(corpus: &[(String, TypedModule)]) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    for (_, m) in corpus {
        *counts.entry("expressions".to_string()).or_insert(0) += m.expressions();
        for (why, n) in m.opaque() {
            *counts.entry(why.id().to_string()).or_insert(0) += n;
            *counts.entry("ir_opaque_exprs".to_string()).or_insert(0) += n;
        }
    }
    counts
}

fn baseline(root: &Path) -> BTreeMap<String, usize> {
    let text = std::fs::read_to_string(root.join(BASELINE)).unwrap_or_default();
    text.lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split_once(" | "))
        .map(|(k, v)| (k.to_string(), v.trim().parse().expect("a count")))
        .collect()
}

/// What is worse than the baseline: a reason that counts more, or expressions the pass no longer reaches.
fn worse(now: &BTreeMap<String, usize>, was: &BTreeMap<String, usize>) -> Vec<String> {
    let at = |m: &BTreeMap<String, usize>, k: &str| m.get(k).copied().unwrap_or(0);
    let mut out: Vec<String> = now
        .iter()
        .filter(|(k, n)| *k != "expressions" && **n > at(was, k))
        .map(|(k, n)| format!("{k}: {} -> {n}", at(was, k)))
        .collect();
    if at(now, "expressions") < at(was, "expressions") {
        out.push(format!(
            "expressions typed: {} -> {}",
            at(was, "expressions"),
            at(now, "expressions")
        ));
    }
    out
}

fn places(corpus: &[(String, TypedModule)]) -> String {
    let mut out = String::new();
    for (file, m) in corpus {
        for (function, body) in &m.bodies {
            for e in body.values() {
                if let Some(why) = e.ty.opaque() {
                    let line = e.location.as_ref().map_or(0, |l| l.line);
                    out.push_str(&format!(
                        "  {} {file}:{line} {function}: {}\n",
                        why.id(),
                        e.form
                    ));
                }
            }
        }
    }
    out
}

#[test]
fn the_opaque_count_of_the_conformance_corpus_does_not_rise() {
    let corpus = corpus();
    let (now, was) = (counts(&corpus), baseline(&root()));
    let worse = worse(&now, &was);
    if std::env::var_os("UPDATE_GOLDEN").is_some() && (was.is_empty() || worse.is_empty()) {
        let mut text = String::from(
            "# Expressions of tests/conformance_programs without a static type in the typed IR (tests/ir_opaque_exprs_test.rs).\n\
             # May only fall: `UPDATE_GOLDEN=1` records lower counts. <reason> | <count>; the first line is the total.\n",
        );
        let first = (
            "ir_opaque_exprs".to_string(),
            now.get("ir_opaque_exprs").copied().unwrap_or(0),
        );
        for (k, n) in
            std::iter::once((&first.0, &first.1)).chain(now.iter().filter(|(k, _)| **k != first.0))
        {
            text.push_str(&format!("{k} | {n}\n"));
        }
        std::fs::write(root().join(BASELINE), text).unwrap();
        return;
    }
    assert!(!was.is_empty(), "{BASELINE} is missing");
    assert!(
        worse.is_empty(),
        "the typed IR knows fewer types than its baseline ({BASELINE}):\n  {}\nuntyped now:\n{}",
        worse.join("\n  "),
        places(&corpus)
    );
}

/// The gate itself: one expression form that loses its type, or that the pass no longer visits, turns it red.
#[test]
fn a_planted_untyped_arm_turns_the_gate_red() {
    let mut corpus = corpus();
    let was = counts(&corpus);
    assert!(worse(&was, &was).is_empty());
    let arm = |f: &mut dyn FnMut(&mut TypedExpr), c: &mut Vec<(String, TypedModule)>| {
        c.iter_mut()
            .flat_map(|(_, m)| m.bodies.iter_mut())
            .flat_map(|(_, b)| b.values_mut())
            .filter(|e| e.form == "index")
            .for_each(f);
    };
    arm(&mut |e| e.ty = ValueType::Opaque(Why::NoRule), &mut corpus);
    let red = worse(&counts(&corpus), &was);
    assert!(
        red.iter().any(|l| l.starts_with("no-rule: "))
            && red.iter().any(|l| l.starts_with("ir_opaque_exprs: ")),
        "{red:?}"
    );
    for (_, body) in corpus.iter_mut().flat_map(|(_, m)| m.bodies.iter_mut()) {
        body.retain(|_, e| e.form != "index");
    }
    let red = worse(&counts(&corpus), &was);
    assert!(
        red.iter().any(|l| l.starts_with("expressions typed: ")),
        "{red:?}"
    );
}

// ---- what the types say

/// Every typed expression at `line` (1-based) of the given form. The parser places a name at the token after it, so a
/// line whose last expression counts ends in `;`.
fn at<'m>(m: &'m TypedModule, line: usize, form: &str) -> Vec<&'m TypedExpr> {
    let mut found: Vec<&TypedExpr> = m
        .bodies
        .iter()
        .flat_map(|(_, b)| b.values())
        .filter(|e| e.form == form && e.location.as_ref().is_some_and(|l| l.line == line))
        .collect();
    found.sort_by_key(|e| e.location.as_ref().map(|l| l.column));
    found
}

const I32: ValueType = ValueType::Int {
    signed: true,
    width: Width::Bits(32),
};
const U8: ValueType = ValueType::Int {
    signed: false,
    width: Width::Bits(8),
};

// Statements, names, operators and values built in place.

/// A number has the width its declaration, the other operand or the solver gives it, not the default.
#[test]
fn a_number_has_its_exact_width() {
    let m = typed(
        "struct Pixel { r: u8 }\n\
         fn sum(xs: Vec<i32>) -> i32 {\n\
             let mut total = 0;\n\
             for x in xs { total = total + x }\n\
             total\n\
         }\n\
         fn main() {\n\
             let p = Pixel { r: 7 };\n\
             let next = p.r + 1;\n\
             let all: Vec<i32> = [1, 2];\n\
             let part = 1.5 * 2;\n\
         }\n",
    );
    assert_eq!(
        at(&m, 3, "literal")[0].ty,
        I32,
        "`total` takes the width of what is added to it"
    );
    assert_eq!(at(&m, 8, "literal")[0].ty, U8);
    assert_eq!(at(&m, 9, "literal")[0].ty, U8, "a literal beside a `u8`");
    assert!(
        at(&m, 10, "literal").iter().all(|e| e.ty == I32),
        "a list literal declared `Vec<i32>`"
    );
    assert_eq!(at(&m, 11, "binary")[0].ty, ValueType::FLOAT);
}

/// A read shares, changes, moves or copies the value; no borrow, copy call or conversion of an output language.
#[test]
fn a_read_says_what_it_does_to_the_value() {
    let m = typed(
        "struct Tag { name: string, n: int }\n\
         fn rename(t: Tag) -> Tag {\n\
             let mut out = t;\n\
             out.n = out.n + 1;\n\
             return out;\n\
         }\n\
         fn main() {\n\
             let all: Vec<string> = [\"a\"];\n\
             let again = all;\n\
             let first = all[0];\n\
             for one in again { let kept = one; }\n\
         }\n",
    );
    assert_eq!(uses(&m, 4, "name"), [Use::Changed, Use::Shared]);
    assert_eq!(uses(&m, 5, "name"), [Use::Moved]);
    assert_eq!(
        uses(&m, 9, "name"),
        [Use::Copied],
        "`all` is read after `let again = all`, so `again` is a copy"
    );
    assert_eq!(
        uses(&m, 10, "index"),
        [Use::Copied],
        "an element stays in its list"
    );
    // Whether `one` leaves its list is a fact of the loop, which the pass does not have: it says nothing.
    assert!(at(&m, 11, "name")
        .iter()
        .any(|e| e.ty == ValueType::Text && e.usage.is_none()));
}

/// `i - i / 2` and its `i / 2` end at one place: only the whole, which is stored as an `int`, is converted.
#[test]
fn only_the_stored_value_is_converted() {
    let m = typed(
        "fn halves(lines: Vec<string>) -> Vec<int> {\n\
             let mut out = Vec::new()\n\
             let mut i = 0\n\
             while i < lines.len() {\n\
                 out.push(i - i / 2)\n\
                 i = i + 1\n\
             }\n\
             out\n\
         }\n\
         fn main() {}\n",
    );
    let stored: Vec<_> = at(&m, 5, "binary")
        .iter()
        .map(|e| e.converted_to.clone())
        .collect();
    let whole = stored.iter().filter(|c| **c == Some(ValueType::INT));
    let parts = stored.iter().filter(|c| c.is_none());
    assert_eq!((whole.count(), parts.count()), (1, 1), "{stored:?}");
}

/// The value types have no name for what only an output language has: such a type is counted, not encoded.
#[test]
fn a_type_of_an_output_language_is_opaque() {
    let m = typed("use std::rc::Rc\nfn hold(x: Rc<int>) {\n    let y = x\n}\nfn main() {}\n");
    assert_eq!(m.opaque().get(&Why::BackendType), Some(&1));
}

fn uses(m: &TypedModule, line: usize, form: &str) -> Vec<Use> {
    at(m, line, form)
        .into_iter()
        .filter_map(|e| e.usage)
        .collect()
}

// Calls, patterns and closures.

/// A call gives its arguments the declared types and has the declared result; a pattern names the parts of a value.
#[test]
fn a_call_and_a_pattern_have_the_types_of_the_declaration() {
    let m = typed(
        "enum Shape { Dot, Circle(f32) }\n\
         fn sum(xs: Vec<i32>, by: i32) -> i32 { by }\n\
         fn main() {\n\
             let s = Shape::Circle(1.5);\n\
             let n = sum([1, 2], 3);\n\
             match s { Shape::Circle(r) => { let kept = r; } Shape::Dot => {} }\n\
             let add = |n: i32| n + 1;\n\
             let more = add(2);\n\
             let long = \"abc\".len();\n\
         }\n",
    );
    assert_eq!(
        at(&m, 4, "call")[0].ty,
        ValueType::User("Shape".into(), vec![])
    );
    assert_eq!(at(&m, 4, "literal")[0].ty, ValueType::Float { bits: 32 });
    assert!(at(&m, 5, "literal").iter().all(|e| e.ty == I32));
    assert_eq!(at(&m, 5, "call")[0].ty, I32);
    assert!(at(&m, 6, "name")
        .iter()
        .any(|e| e.ty == ValueType::Float { bits: 32 }));
    for line in [7, 8] {
        assert!(at(&m, line, "literal").iter().all(|e| e.ty == I32));
    }
    assert_eq!(at(&m, 9, "method call")[0].ty, ValueType::INDEX);
}

/// What the callee does with an argument is what the call's read of it does.
#[test]
fn a_call_says_what_it_does_to_its_receiver_and_arguments() {
    let m = typed(
        "struct Tag { name: string, n: int }\n\
         impl Tag { fn bump(self) { self.n = self.n + 1 } }\n\
         fn read(t: Tag) -> int { t.n }\n\
         fn main() {\n\
             let name = \"a\".to_string();\n\
             let mut all: Vec<string> = [];\n\
             all.push(name);\n\
             let mut t = Tag { name: \"b\", n: 1 };\n\
             t.bump();\n\
             read(t);\n\
         }\n",
    );
    assert_eq!(
        uses(&m, 7, "name"),
        [Use::Changed, Use::Moved],
        "`push` changes the list and keeps the text"
    );
    assert_eq!(uses(&m, 9, "name"), [Use::Changed]);
    assert_eq!(uses(&m, 10, "name"), [Use::Shared]);
}

/// `find(..) ?? -1` is an `int`: the index inside the option is converted to it.
#[test]
fn an_index_with_a_signed_default_is_an_int() {
    let m = typed("fn main() {\n    let at = \"abc\".find(\"b\") ?? -1;\n}\n");
    let index = at(&m, 2, "method call");
    let option = |of| Some(ValueType::Optional(Box::new(of)));
    assert!(index
        .iter()
        .any(|e| Some(e.ty.clone()) == option(ValueType::INDEX)
            && e.converted_to == option(ValueType::INT)));
    assert!(index.iter().any(|e| e.ty == ValueType::INT));
}

// Type parameters.

/// What a value is given fixes the type parameters of its declaration, through options, closures and the core surface.
#[test]
fn an_argument_fixes_a_type_parameter() {
    let m = typed(
        "struct Boxed<T> { value: T }\n\
         fn first<T>(xs: Vec<T>) -> Option<T> { xs.into_iter().next() }\n\
         fn main() {\n\
             let b = Boxed { value: \"a\" };\n\
             let w = first([\"x\", \"y\"]);\n\
             let lens = [\"ab\", \"c\"].map(|t| t.len()).collect::<Vec<usize>>();\n\
             let counts = [1, 2, 3].group_by(|x| x % 2 == 0);\n\
             println(\"${b.value} ${w.is_some()} ${lens.len()} ${counts.len()}\");\n\
         }\n",
    );
    assert_eq!(
        at(&m, 4, "struct")[0].ty,
        ValueType::User("Boxed".into(), vec![ValueType::Text])
    );
    assert_eq!(
        at(&m, 5, "call")[0].ty,
        ValueType::Optional(Box::new(ValueType::Text))
    );
    assert!(at(&m, 6, "method call")
        .iter()
        .any(|e| e.ty == ValueType::List(Box::new(ValueType::INDEX))));
    let list = ValueType::List(Box::new(ValueType::INT));
    assert_eq!(
        at(&m, 7, "method call")[0].ty,
        ValueType::Core(Core::Map, vec![ValueType::Bool, list])
    );
    assert!(
        m.opaque().is_empty(),
        "a generic function's own `T` is a type: {:?}",
        m.opaque()
    );
}

/// A later use says what a `let` left open.
#[test]
fn a_later_use_fixes_what_a_let_left_open() {
    let m = typed(
        "fn take(xs: Vec<u8>) {}\n\
         fn main() {\n\
             let mut log = [];\n\
             log.push(\"a\");\n\
             let mut bytes = [];\n\
             take(bytes);\n\
         }\n",
    );
    assert_eq!(
        at(&m, 3, "list")[0].ty,
        ValueType::List(Box::new(ValueType::Text))
    );
    assert_eq!(at(&m, 5, "list")[0].ty, ValueType::List(Box::new(U8)));
}

/// A type parameter of the method must not stand in for one of the receiver's: `fold<A>` sorts before the list's `T`.
#[test]
fn a_methods_own_parameter_does_not_fix_the_receivers() {
    let m = typed(
        "fn main() {\n\
             let mut xs = [];\n\
             let total = xs.fold(\"\", |a, x| a);\n\
         }\n",
    );
    assert_eq!(
        at(&m, 2, "list")[0].ty,
        ValueType::List(Box::new(ValueType::Opaque(Why::Unfixed))),
        "the element of `xs` is not the type of the initial value, and nothing else says what it is"
    );
}

/// The surface `Any` is about the receiver as a whole, so its `T` is not the element: `cmp(other: &T)` binds the whole list.
#[test]
fn a_methods_whole_receiver_parameter_does_not_fix_the_element() {
    let m = typed(
        "fn main() {\n\
             let mut xs = [];\n\
             let ys = [1];\n\
             xs.cmp(&ys);\n\
         }\n",
    );
    assert_eq!(
        at(&m, 2, "list")[0].ty,
        ValueType::List(Box::new(ValueType::Opaque(Why::Unfixed))),
        "`xs` is not a list of lists; what `cmp` says of the whole list is not carried to its element"
    );
}

/// An iterator method called on a map walks its `(key, value)` entries: the entry is not the map's key.
#[test]
fn a_maps_entry_does_not_fix_its_key() {
    let m = typed(
        "fn main() {\n\
             let mut counts = HashMap::new();\n\
             let hits = counts.filter(|e: (int, string)| true);\n\
         }\n",
    );
    let unfixed = ValueType::Opaque(Why::Unfixed);
    let map = ValueType::Core(Core::Map, vec![unfixed.clone(), unfixed]);
    let all: Vec<_> = m.bodies.iter().flat_map(|(_, b)| b.values()).collect();
    let maps: Vec<_> = all
        .iter()
        .filter(|e| matches!(e.ty, ValueType::Core(Core::Map, _)))
        .map(|e| e.ty.clone())
        .collect();
    assert!(
        !maps.is_empty() && maps.iter().all(|t| *t == map),
        "a map whose key and value nothing fixed: {maps:?}"
    );
}

// Traits.

/// A value known only by the trait its type implements has the methods the trait declares: through a bound, a `where`
/// clause, a trait that the bound requires, and `self` in a default method. The trait's own type parameter is what the
/// bound says.
#[test]
fn a_trait_gives_its_methods_their_types() {
    let m = typed(
        "trait Named { fn name(self) -> string }\n\
         trait Animal: Named {\n\
             fn legs(self) -> i32\n\
             fn show(self) -> string {\n\
                 let n = self.legs();\n\
                 let t = self.name();\n\
                 return t;\n\
             }\n\
         }\n\
         trait Source<T> { fn next_of(self, step: u8) -> Option<T> }\n\
         fn both<A: Animal, S>(a: A, s: S) where S: Source<f32> {\n\
             let n = a.legs();\n\
             let t = a.name();\n\
             let v = s.next_of(1);\n\
         }\n\
         fn main() {}\n",
    );
    let of = |line: usize| at(&m, line, "method call")[0].ty.clone();
    assert_eq!(of(5), I32, "a method of the trait itself");
    assert_eq!(of(6), ValueType::Text, "a method of a trait it requires");
    assert_eq!(of(12), I32);
    assert_eq!(of(13), ValueType::Text);
    assert_eq!(
        of(14),
        ValueType::Optional(Box::new(ValueType::Float { bits: 32 })),
        "`Source<f32>` says what `T` is"
    );
    assert_eq!(
        at(&m, 14, "literal")[0].ty,
        U8,
        "the argument takes the declared width"
    );
    assert!(m.opaque().is_empty(), "{:?}", m.opaque());
}

/// A type parameter and `Self` are the type the caller or the implementation chose: results and associated functions
/// that name them have that type, and a method's own type parameter stays apart from the trait's.
#[test]
fn a_traits_self_is_the_type_that_implements_it() {
    let m = typed(
        "trait Shape {\n\
             fn unit() -> Self\n\
             fn grown(self, by: int) -> Self\n\
             fn pick<U>(self, other: U) -> U\n\
             fn twice(self) -> Self { let g = self.grown(2); return g; }\n\
         }\n\
         fn work<T: Shape>(t: T) {\n\
             let u = T::unit();\n\
             let g = u.grown(1);\n\
             let p = g.pick(\"a\");\n\
         }\n\
         fn main() {}\n",
    );
    let param = |n: &str| ValueType::Param(n.into());
    assert_eq!(at(&m, 5, "method call")[0].ty, param("Self"));
    assert!(at(&m, 8, "call")
        .iter()
        .chain(&at(&m, 8, "method call"))
        .any(|e| e.ty == param("T")));
    assert_eq!(at(&m, 9, "method call")[0].ty, param("T"));
    assert_eq!(at(&m, 10, "method call")[0].ty, ValueType::Text);
}

/// What no trait of the program declares stays untyped with its reason, and so does what two of them declare.
#[test]
fn a_method_no_single_trait_declares_is_opaque() {
    let m = typed(
        "trait A { fn size(self) -> int }\n\
         trait B { fn size(self) -> string }\n\
         fn both<T: A + B, U: Display>(t: T, u: U) {\n\
             let n = t.size();\n\
             let w = u.width();\n\
         }\n\
         fn main() {}\n",
    );
    for line in [4, 5] {
        assert_eq!(
            at(&m, line, "method call")[0].ty,
            ValueType::Opaque(Why::Trait)
        );
    }
}

/// One name declared twice is what both declarations say: `X::from` gives an `X` whatever it takes, and a function two
/// modules declare with different results has none here.
#[test]
fn a_name_declared_twice_is_what_both_say() {
    let m = typed(
        "struct Id { n: f32 }\n\
         impl From<f32> for Id { fn from(n: f32) -> Id { Id { n: n } } }\n\
         impl From<string> for Id { fn from(s: string) -> Id { Id { n: 0 } } }\n\
         mod a { pub fn size() -> int { 1 } }\n\
         mod b { pub fn size() -> string { \"b\" } }\n\
         fn main() {\n\
             let i = Id::from(3);\n\
             let s = a::size();\n\
         }\n",
    );
    let any = |line: usize| {
        let calls = [at(&m, line, "call"), at(&m, line, "method call")].concat();
        calls[0].ty.clone()
    };
    assert_eq!(any(7), ValueType::User("Id".into(), vec![]));
    assert_eq!(
        at(&m, 7, "literal")[0].ty,
        ValueType::Float { bits: 32 },
        "an untyped `3` fits the declaration that takes a number"
    );
    assert_eq!(any(8), ValueType::Opaque(Why::Undeclared));
}

/// An operator that two traits of one name declare (`Mul<f32>` scales, `Mul<Vec2>` is the dot product) gives the result of
/// the declaration that takes the other operand, and so does a method called by its name.
#[test]
fn an_operator_declared_twice_is_the_one_that_takes_the_operand() {
    let m = typed(
        "struct Vec2 { x: f32, y: f32 }\n\
         impl Mul<f32> for Vec2 { fn mul(self, k: f32) -> Vec2 { Vec2 { x: self.x * k, y: self.y * k } } }\n\
         impl Mul<Vec2> for Vec2 { fn mul(self, o: Vec2) -> f32 { self.x * o.x + self.y * o.y } }\n\
         fn main() {\n\
             let v = Vec2 { x: 1.0, y: 2.0 };\n\
             let dot = v * v;\n\
             let far = v * 2.0;\n\
             let two = v * 2;\n\
             let len = v.mul(v);\n\
         }\n",
    );
    let (vec2, f32) = (
        ValueType::User("Vec2".into(), vec![]),
        ValueType::Float { bits: 32 },
    );
    let of = |line: usize, form: &str| at(&m, line, form)[0].ty.clone();
    assert_eq!(of(6, "binary"), f32);
    assert_eq!(of(7, "binary"), vec2);
    assert_eq!(
        of(8, "binary"),
        vec2,
        "an untyped `2` is a number, so it scales"
    );
    assert_eq!(of(9, "method call"), f32);
}
