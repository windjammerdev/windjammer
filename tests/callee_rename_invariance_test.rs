#![cfg(any(
    not(any(
        feature = "parser_tests",
        feature = "analyzer_tests",
        feature = "codegen_tests",
        feature = "interpreter_tests",
        feature = "conformance_tests",
        feature = "integration_tests",
    )),
    feature = "conformance_tests",
    feature = "integration_tests",
))]

//! The name of a function never decides what a call means. Every program here declares a callee `@F@` (a free function, a
//! method, a closure in a `let`, a `fn(..)` parameter) beside a call that could be mistaken for a call of it: a method of the
//! same name on another type, a std method or function, a second declaration in another scope. The program is run once with a
//! name nothing else has and once with the name that clashes. `wj check`, the interpreter and the generated Rust must agree.
//!
//! The oracle is the program itself under the other name, so no case holds an expected text. A link by bare name anywhere
//! (analyzer, inference, IR, checker, Rust backend) shows up as a difference.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

/// The name no other declaration has.
const UNIQUE: &str = "zqx";

const TYPES: &str = "struct Doc { items: Vec<int> }\nstruct Node { id: int }\nstruct Holder { t: string, u: string }\n";

/// `(id, method, declarations, body of main)`: a method call `recv.<method>(..)`.
const SITES: &[(&str, &str, &str, &str)] = &[
    (
        "vec_int",
        "remove",
        r#"fn go(o: Doc, k: int) { o.items.remove(k) }"#,
        r#"let mut o = Doc { items: [1, 2, 3] }
    let k = 1
    go(o, k)
    println("${o.items.len()} ${k}")"#,
    ),
    (
        "vec_push_int",
        "push",
        r#"fn go(o: Doc, k: int) { o.items.push(k) }"#,
        r#"let mut o = Doc { items: [1] }
    let k = 1
    go(o, k)
    println("${o.items.len()} ${k}")"#,
    ),
    (
        "vec_push_struct",
        "push",
        r#"struct L { xs: Vec<Doc> }
fn go(o: L, k: Doc) { o.xs.push(k) }"#,
        r#"let mut o = L { xs: [] }
    let k = Doc { items: [] }
    go(o, k)
    println("${o.xs.len()}")"#,
    ),
    (
        "vec_push_str",
        "push",
        r#"struct L { xs: Vec<string> }
fn go(o: L, k: string) { o.xs.push(k) }"#,
        r#"let mut o = L { xs: [] }
    let k = "q"
    go(o, k)
    println("${o.xs[0]}")"#,
    ),
    (
        "vec_contains",
        "contains",
        r#"fn go(o: Doc, k: int) -> bool { o.items.contains(k) }"#,
        r#"let o = Doc { items: [1] }
    let k = 1
    println("${go(o, k)}")"#,
    ),
    (
        "vec_contains_str",
        "contains",
        r#"struct L { xs: Vec<string> }
fn go(o: L, k: string) -> bool { o.xs.contains(k) }"#,
        r#"let o = L { xs: ["a"] }
    let k = "a"
    println("${go(o, k)} ${k}")"#,
    ),
    (
        "map_insert",
        "insert",
        r#"use std::collections::HashMap
struct M { m: HashMap<string, int> }
fn go(o: M, k: string, v: int) { o.m.insert(k, v) }"#,
        r#"let mut o = M { m: HashMap::new() }
    let k = "a"
    go(o, k, 3)
    println("${o.m.len()}")"#,
    ),
    (
        "map_get",
        "get",
        r#"use std::collections::HashMap
struct M { m: HashMap<string, int> }
fn go(o: M, k: string) -> int { o.m.get(k).unwrap_or(7) }"#,
        r#"let mut o = M { m: HashMap::new() }
    let k = "a"
    println("${go(o, k)} ${k}")"#,
    ),
    (
        "str_find",
        "contains",
        r#"fn go(s: string, k: string) -> bool { s.contains(k) }"#,
        r#"let k = "b"
    println("${go("abc", k)} ${k}")"#,
    ),
    (
        "user_read",
        "data",
        r#"struct D { names: Vec<string> }
impl D {
    fn data(self, n: Node) -> string { self.names[n.id].clone() }
}
fn go(o: D, n: Node) -> string { o.data(n) }"#,
        r#"let o = D { names: ["x", "y"] }
    let n = Node { id: 1 }
    println("${go(o, n)} ${n.id}")"#,
    ),
    (
        "user_mutarg",
        "fill",
        r#"struct D { k: int }
impl D {
    fn fill(self, n: Node) { n.id = self.k }
}
fn go(o: D, n: Node) { o.fill(n) }"#,
        r#"let o = D { k: 4 }
    let mut n = Node { id: 1 }
    go(o, n)
    println("${n.id}")"#,
    ),
    (
        "user_mutself",
        "step",
        r#"struct D { k: int }
impl D {
    fn step(self, by: int) { self.k += by }
}
fn go(o: D, by: int) { o.step(by) }"#,
        r#"let mut o = D { k: 4 }
    let by = 2
    go(o, by)
    println("${o.k} ${by}")"#,
    ),
    (
        "user_own",
        "keep",
        r#"struct D { ns: Vec<Node> }
impl D {
    fn keep(self, n: Node) { self.ns.push(n) }
}
fn go(o: D, n: Node) { o.keep(n) }"#,
        r#"let mut o = D { ns: [] }
    let n = Node { id: 2 }
    go(o, n)
    println("${o.ns.len()}")"#,
    ),
    (
        "user_str",
        "label",
        r#"struct D { k: int }
impl D {
    fn label(self, a: string) -> string { "${a}${self.k}" }
}
fn go(o: D, a: string) -> string { o.label(a) }"#,
        r#"let o = D { k: 4 }
    let a = "z"
    println("${go(o, a)} ${a}")"#,
    ),
    (
        "field_recv",
        "step",
        r#"struct D { k: int }
impl D {
    fn step(self, by: int) { self.k += by }
}
struct W { d: D, n: int }
impl W {
    fn run(self, by: int) { self.d.step(by) }
    fn peek(self) -> int { self.d.k }
}"#,
        r#"let mut w = W { d: D { k: 4 }, n: 0 }
    let by = 2
    w.run(by)
    println("${w.peek()} ${by}")"#,
    ),
    (
        "field_recv_read",
        "size",
        r#"struct D { k: int }
impl D {
    fn size(self, by: Node) -> int { self.k + by.id }
}
struct W { d: D, by: Node }
impl W {
    fn run(self) -> int { self.d.size(self.by) }
}"#,
        r#"let w = W { d: D { k: 4 }, by: Node { id: 3 } }
    println("${w.run()} ${w.by.id}")"#,
    ),
    (
        "local_recv",
        "size",
        r#"struct D { k: int }
impl D {
    fn size(self, by: Node) -> int { self.k + by.id }
}
fn go(by: Node) -> int {
    let d = D { k: 1 }
    d.size(by)
}"#,
        r#"let by = Node { id: 3 }
    println("${go(by)} ${by.id}")"#,
    ),
    (
        "local_recv_mut",
        "fill",
        r#"struct D { k: int }
impl D {
    fn fill(self, n: Node) { n.id = self.k }
}
fn go(n: Node) {
    let d = D { k: 9 }
    d.fill(n)
}"#,
        r#"let mut n = Node { id: 3 }
    go(n)
    println("${n.id}")"#,
    ),
    (
        "same_method",
        "step",
        r#"struct D { k: int }
impl D {
    fn step(self) -> int { self.k += 1; self.k }
    fn twice(self) -> int { self.step() + self.step() }
}"#,
        r#"let mut d = D { k: 1 }
    println("${d.twice()} ${d.k}")"#,
    ),
    (
        "self_method_read",
        "size",
        r#"struct D { k: int }
impl D {
    fn size(self) -> int { self.k }
    fn twice(self) -> int { self.size() + self.size() }
}"#,
        r#"let d = D { k: 1 }
    println("${d.twice()} ${d.k}")"#,
    ),
    (
        "chain",
        "data",
        r#"struct D { names: Vec<string> }
impl D {
    fn data(self, n: Node) -> string { self.names[n.id].clone() }
}
struct W { d: D }
fn go(w: W, n: Node) -> int { w.d.data(n).len() + n.id }"#,
        r#"let w = W { d: D { names: ["x", "y"] } }
    let n = Node { id: 1 }
    println("${go(w, n)} ${n.id}")"#,
    ),
    (
        "trait_m",
        "draw",
        r#"trait Shape {
    fn draw(self, n: Node) -> int
}
struct Sq { k: int }
impl Shape for Sq {
    fn draw(self, n: Node) -> int { self.k * n.id }
}
fn go(s: Sq, n: Node) -> int { s.draw(n) }"#,
        r#"let s = Sq { k: 2 }
    let n = Node { id: 5 }
    println("${go(s, n)} ${n.id}")"#,
    ),
    (
        "if_cond",
        "size",
        r#"struct D { k: int }
impl D {
    fn size(self, by: Node) -> bool { self.k > by.id }
}
fn go(o: D, by: Node) -> int {
    if o.size(by) { by.id } else { 0 }
}"#,
        r#"let o = D { k: 5 }
    let by = Node { id: 3 }
    println("${go(o, by)} ${by.id}")"#,
    ),
    (
        "loop_body",
        "push",
        r#"fn go(o: Doc, ks: Vec<int>) {
    for k in ks { o.items.push(k) }
}"#,
        r#"let mut o = Doc { items: [] }
    let ks = [1, 2]
    go(o, ks)
    println("${o.items.len()} ${ks.len()}")"#,
    ),
    (
        "bare_in_impl",
        "fill",
        r#"struct D { b: Doc, k: int }
impl D {
    fn fill(self, b: Doc) -> int { b.items.push(self.k); self.k += 1; self.k }
}"#,
        r#"let mut d = D { b: Doc { items: [] }, k: 1 }
    let mut b = Doc { items: [] }
    println("${d.fill(b)} ${b.items.len()} ${d.k}")"#,
    ),
];

/// `(id, declaration of the free function @F@, its use in main)`.
const FUNCTIONS: &[(&str, &str, &str)] = &[
    (
        "mut",
        r#"fn @F@(d: Doc) { d.items.push(0) }"#,
        r#"let mut z = Doc { items: [5] }
    @F@(z)
    println("${z.items.len()}")"#,
    ),
    (
        "read",
        r#"fn @F@(d: Doc) -> int { d.items.len() }"#,
        r#"let z = Doc { items: [5] }
    println("${@F@(z)}")"#,
    ),
    (
        "own",
        r#"fn @F@(d: Doc) -> Doc { d }"#,
        r#"let z = Doc { items: [5] }
    let zz = @F@(z)
    println("${zz.items.len()}")"#,
    ),
    (
        "str",
        r#"fn @F@(d: string) -> int { d.len() }"#,
        r#"println("${@F@("abc")}")"#,
    ),
    (
        "mut2",
        r#"fn @F@(n: int, d: Doc) { d.items.push(n) }"#,
        r#"let mut z = Doc { items: [5] }
    @F@(3, z)
    println("${z.items.len()}")"#,
    ),
    (
        "strown",
        r#"fn @F@(d: string, e: string) -> Holder { Holder { t: d, u: e } }"#,
        r#"let z = @F@("a", "b")
    println("${z.t}${z.u}")"#,
    ),
];

/// `(id, the method @F@ of the unrelated type E, its use in main)`.
const METHODS: &[(&str, &str, &str)] = &[
    (
        "mut",
        r#"fn @F@(self, d: Doc) { d.items.push(self.k) }"#,
        r#"let e = E { k: 2 }
    let mut z = Doc { items: [5] }
    e.@F@(z)
    println("${z.items.len()}")"#,
    ),
    (
        "read",
        r#"fn @F@(self, d: Doc) -> int { d.items.len() + self.k }"#,
        r#"let e = E { k: 2 }
    let z = Doc { items: [5] }
    println("${e.@F@(z)}")"#,
    ),
    (
        "own",
        r#"fn @F@(self, d: Doc) -> Doc { d }"#,
        r#"let e = E { k: 2 }
    let z = Doc { items: [5] }
    let zz = e.@F@(z)
    println("${zz.items.len()}")"#,
    ),
    (
        "strown",
        r#"fn @F@(self, d: string) -> Holder { Holder { t: d, u: "u" } }"#,
        r#"let e = E { k: 2 }
    let z = e.@F@("a")
    println("${z.t}${z.u}")"#,
    ),
    (
        "mutself",
        r#"fn @F@(self, n: int) { self.k += n }"#,
        r#"let mut e = E { k: 2 }
    e.@F@(3)
    println("${e.k}")"#,
    ),
    (
        "mutnode",
        r#"fn @F@(self, n: Node) { n.id = self.k }"#,
        r#"let e = E { k: 2 }
    let mut z = Node { id: 5 }
    e.@F@(z)
    println("${z.id}")"#,
    ),
];

/// `(id, closure, its uses in main)`.
const CLOSURES: &[(&str, &str, &str)] = &[
    (
        "ss",
        r#"|a: string, b: string| "${a}-${b}""#,
        r#"let x = "l"
    let y = "r"
    println("${@F@(x, y)} ${@F@("p", "q")}")"#,
    ),
    (
        "vv",
        r#"|a: Vec<int>, b: Vec<int>| a.len() + b.len()"#,
        r#"let x = [1]
    let y = [2, 3]
    println("${@F@(x, y)}")"#,
    ),
    (
        "untyped_int",
        r#"|a, b| a + b"#,
        r#"println("${@F@(1, 2)}")"#,
    ),
    (
        "untyped_one",
        r#"|a| a - 1"#,
        r#"let q = 5
    println("${@F@(q)}")"#,
    ),
    (
        "struct",
        r#"|a: Node| a.id * 10"#,
        r#"let n = Node { id: 3 }
    println("${@F@(n)}")"#,
    ),
    (
        "str_int",
        r#"|a: string, n: int| "${a}${n}""#,
        r#"let x = "l"
    println(@F@(x, 3))"#,
    ),
    (
        "float",
        r#"|a: float, b: float| a * b"#,
        r#"let x = 1.5
    println("${@F@(x, 2.0)}")"#,
    ),
    ("noarg", r#"|| 4"#, r#"println("${@F@()}")"#),
    (
        "ret",
        r#"|a: int| a * 2"#,
        r#"let r = @F@(4)
    let s: int = r + 1
    println("${s}")"#,
    ),
];

/// Names std declares as a function, a method, a macro or a module.
const STD_NAMES: &[&str] = &[
    "join", "trim", "len", "min", "push", "contains", "format", "write", "map", "spawn", "remove",
    "json",
];

/// `(id, clashing names, program)`: whole programs where a local value, a free function or a second type is `@F@`.
const PROGRAMS: &[(&str, &[&str], &str)] = &[
    (
        "bare_free_in_impl",
        &["fill"],
        r#"struct Doc { items: Vec<int> }
struct Node { id: int }
struct Holder { t: string, u: string }
fn @F@(b: Doc) -> int { b.items.len() }
struct P { b: Doc, k: int }
impl P {
    fn fill(self, b: Doc) -> int { b.items.push(self.k); self.k += 1; self.k }
    fn peek(self) -> int { @F@(self.b) }
}
fn main() {
    let p = P { b: Doc { items: [1] }, k: 1 }
    println("${p.peek()} ${p.b.items.len()}")
}"#,
    ),
    (
        "bare_free_mut_in_impl",
        &["fill"],
        r#"struct Doc { items: Vec<int> }
struct Node { id: int }
struct Holder { t: string, u: string }
fn @F@(b: Doc) { b.items.push(1) }
struct P { b: Doc, k: int }
impl P {
    fn fill(self, b: Doc) -> int { b.items.len() + self.k }
    fn grow(self) { @F@(self.b) }
}
fn main() {
    let mut p = P { b: Doc { items: [1] }, k: 1 }
    p.grow()
    println("${p.b.items.len()}")
}"#,
    ),
    (
        "clo_own_fn",
        &["bump"],
        r#"struct C { n: int }
fn bump(c: C) { c.n += 1 }
fn run(c: C) -> int {
    let @F@ = |x: C| x.n * 10
    @F@(c)
}
fn main() {
    let c = C { n: 4 }
    println("${run(c)}")
    let mut d = C { n: 1 }
    bump(d)
    println("${d.n}")
}"#,
    ),
    (
        "clo_own_fn_field",
        &["bump"],
        r#"struct C { n: int }
fn bump(c: C) { c.n += 1 }
struct W { c: C }
impl W {
    fn run(self) -> int {
        let @F@ = |x: C| x.n * 10
        @F@(self.c)
    }
}
fn main() {
    let w = W { c: C { n: 4 } }
    println("${w.run()}")
    let mut d = C { n: 1 }
    bump(d)
    println("${d.n}")
}"#,
    ),
    (
        "param_own_fn",
        &["bump"],
        r#"struct C { n: int }
fn bump(c: C) { c.n += 1 }
fn run(c: C, @F@: fn(int) -> int) -> int { @F@(c.n) }
fn main() {
    let c = C { n: 4 }
    println("${run(c, |x| x + 1)}")
    let mut d = C { n: 1 }
    bump(d)
    println("${d.n}")
}"#,
    ),
    (
        "param_own_fn_struct",
        &["bump"],
        r#"struct C { n: int }
fn bump(c: C) { c.n += 1 }
fn run(c: C, @F@: fn(C) -> int) -> int { @F@(c) }
fn main() {
    let c = C { n: 4 }
    println("${run(c, |x| x.n + 1)}")
    let mut d = C { n: 1 }
    bump(d)
    println("${d.n}")
}"#,
    ),
    (
        "param_std",
        STD_NAMES,
        r#"fn run(xs: Vec<string>, @F@: fn(string, string) -> string) -> string {
    let mut out = ""
    for x in xs { out = @F@(out, x) }
    out
}
fn main() { println(run(["a", "b"], |a, b| "${a}${b};")) }"#,
    ),
    (
        "clo_shadow_then_free",
        &["bump"],
        r#"struct C { n: int }
fn bump(c: C) { c.n += 1 }
fn run(c: C) {
    if c.n > 0 {
        let @F@ = |x: int| x * 10
        println("${@F@(c.n)}")
    }
    bump(c)
}
fn main() {
    let mut c = C { n: 4 }
    run(c)
    println("${c.n}")
}"#,
    ),
    (
        "mk_ret",
        STD_NAMES,
        r#"struct P { a: string, b: string }
fn make(l: string, r: string) -> P {
    let @F@ = |a, b| P { a: a, b: b }
    @F@(l, r)
}
fn main() {
    let p = make("root", "leaf")
    println("${p.a} ${p.b}")
}"#,
    ),
    (
        "clo_reuse",
        &["bump", "keep", "show"],
        r#"struct C { n: int, s: string }
fn bump(c: C) { c.n += 1 }
fn keep(c: C) -> C { c }
fn show(c: C) -> int { c.n }
fn run(c: C) -> int {
    let @F@ = |x: C| x.n * 10
    let a = @F@(c)
    a + c.n
}
fn main() {
    let c = C { n: 4, s: "q" }
    println("${run(c)}")
    let mut d = C { n: 1, s: "s" }
    bump(d)
    let e = keep(d)
    println("${show(e)}")
}"#,
    ),
    (
        "clo_int_reuse",
        &["bump", "keep", "show"],
        r#"struct C { n: int, s: string }
fn bump(c: C) { c.n += 1 }
fn keep(c: C) -> C { c }
fn show(c: C) -> int { c.n }
fn run(c: C) -> int {
    let @F@ = |x: int| x * 10
    let a = @F@(c.n)
    let b = @F@(c.n)
    a + b + c.n
}
fn main() {
    let c = C { n: 4, s: "q" }
    println("${run(c)}")
    let mut d = C { n: 1, s: "s" }
    bump(d)
    let e = keep(d)
    println("${show(e)}")
}"#,
    ),
    (
        "clo_str_reuse",
        &["bump", "keep", "show"],
        r#"struct C { n: int, s: string }
fn bump(c: C) { c.n += 1 }
fn keep(c: C) -> C { c }
fn show(c: C) -> int { c.n }
fn run(c: C) -> string {
    let @F@ = |x: string| x.len()
    let a = @F@(c.s)
    "${a}${c.s}"
}
fn main() {
    let c = C { n: 4, s: "q" }
    println("${run(c)}")
    let mut d = C { n: 1, s: "s" }
    bump(d)
    let e = keep(d)
    println("${show(e)}")
}"#,
    ),
    (
        "clo_self_field",
        &["bump", "keep", "show"],
        r#"struct C { n: int, s: string }
fn bump(c: C) { c.n += 1 }
fn keep(c: C) -> C { c }
fn show(c: C) -> int { c.n }
struct W { c: C, k: int }
impl W {
    fn run(self) -> int {
        let @F@ = |x: int| x * 10
        @F@(self.k) + @F@(self.c.n)
    }
}
fn main() {
    let w = W { c: C { n: 4, s: "q" }, k: 3 }
    println("${w.run()} ${w.k}")
    let mut d = C { n: 1, s: "s" }
    bump(d)
    let e = keep(d)
    println("${show(e)}")
}"#,
    ),
    (
        "par_self_field",
        &["bump", "keep", "show"],
        r#"struct C { n: int, s: string }
fn bump(c: C) { c.n += 1 }
fn keep(c: C) -> C { c }
fn show(c: C) -> int { c.n }
struct W { c: C, k: int }
impl W {
    fn run(self, @F@: fn(int) -> int) -> int { @F@(self.k) + @F@(self.c.n) }
}
fn main() {
    let w = W { c: C { n: 4, s: "q" }, k: 3 }
    println("${w.run(|x| x + 1)} ${w.k}")
    let mut d = C { n: 1, s: "s" }
    bump(d)
    let e = keep(d)
    println("${show(e)}")
}"#,
    ),
    (
        "par_loop",
        &["bump", "keep", "show"],
        r#"struct C { n: int, s: string }
fn bump(c: C) { c.n += 1 }
fn keep(c: C) -> C { c }
fn show(c: C) -> int { c.n }
fn run(cs: Vec<C>, @F@: fn(int) -> int) -> int {
    let mut t = 0
    for c in cs { t += @F@(c.n) + c.n }
    t
}
fn main() {
    let cs = [C { n: 4, s: "q" }]
    println("${run(cs, |x| x + 1)} ${cs.len()}")
    let mut d = C { n: 1, s: "s" }
    bump(d)
    let e = keep(d)
    println("${show(e)}")
}"#,
    ),
    (
        "par_cond",
        &["bump", "keep", "show"],
        r#"struct C { n: int, s: string }
fn bump(c: C) { c.n += 1 }
fn keep(c: C) -> C { c }
fn show(c: C) -> int { c.n }
fn run(c: C, @F@: fn(int) -> bool) -> int {
    if @F@(c.n) { c.n } else { 0 }
}
fn main() {
    let c = C { n: 4, s: "q" }
    println("${run(c, |x| x > 1)} ${c.n}")
    let mut d = C { n: 1, s: "s" }
    bump(d)
    let e = keep(d)
    println("${show(e)}")
}"#,
    ),
    (
        "par_match",
        &["bump", "keep", "show"],
        r#"struct C { n: int, s: string }
fn bump(c: C) { c.n += 1 }
fn keep(c: C) -> C { c }
fn show(c: C) -> int { c.n }
fn run(c: C, @F@: fn(int) -> int) -> int {
    match @F@(c.n) { 5 => c.n, _ => 0 }
}
fn main() {
    let c = C { n: 4, s: "q" }
    println("${run(c, |x| x + 1)} ${c.n}")
    let mut d = C { n: 1, s: "s" }
    bump(d)
    let e = keep(d)
    println("${show(e)}")
}"#,
    ),
    (
        "par_ret_len",
        &["len", "count", "size"],
        r#"fn run(s: string, @F@: fn(string) -> int) -> int {
    let n = @F@(s)
    n + s.len()
}
fn main() { println("${run("abc", |x| x.len())}") }"#,
    ),
    (
        "clo_ret_float",
        &["min", "max", "sum", "size"],
        r#"fn main() {
    let @F@ = |x: float| x * 2.0
    let y = @F@(1.5)
    println("${y + 1.0}")
}"#,
    ),
    (
        "clo_ret_int",
        &["min", "max", "sum", "size", "count"],
        r#"fn main() {
    let @F@ = |x: int| x * 2
    let y = @F@(3)
    let xs = [1, 2, 3, 4, 5, 6, 7]
    println("${xs[y]} ${y}")
}"#,
    ),
    (
        "par_let_cond",
        &["bump", "keep", "show", "wrap"],
        r#"struct C { n: int, s: string }
fn bump(c: C) { c.n += 1 }
fn keep(c: C) -> C { c }
fn show(c: C) -> int { c.n }
fn wrap(n: int) -> Option<C> { Some(C { n: n, s: "w" }) }
fn run(c: C, @F@: fn(int) -> bool) -> int {
    let ok = @F@(c.n)
    if ok { c.n } else { 0 }
}
fn main() {
    let c = C { n: 4, s: "q" }
    println("${run(c, |x| x > 1)} ${c.n} ${wrap(2).is_some()}")
    let mut d = C { n: 1, s: "s" }
    bump(d)
    let e = keep(d)
    println("${show(e)}")
}"#,
    ),
    (
        "clo_string_ret",
        &["bump", "keep", "show", "wrap"],
        r#"struct C { n: int, s: string }
fn bump(c: C) { c.n += 1 }
fn keep(c: C) -> C { c }
fn show(c: C) -> int { c.n }
fn wrap(n: int) -> Option<C> { Some(C { n: n, s: "w" }) }
fn run(c: C) -> string {
    let @F@ = |x: int| "n${x}"
    let ok = @F@(c.n)
    ok + "!"
}
fn main() {
    let c = C { n: 4, s: "q" }
    println("${run(c)} ${c.n} ${wrap(2).is_some()}")
    let mut d = C { n: 1, s: "s" }
    bump(d)
    let e = keep(d)
    println("${show(e)}")
}"#,
    ),
    (
        "two_types_locals",
        &["fill", "size"],
        r#"struct N { id: int }
struct A { k: int }
impl A { fn fill(self, n: N) { n.id = self.k } }
struct B { k: int }
impl B { fn @F@(self, n: N) -> int { n.id + self.k } }
fn mk() -> A { A { k: 7 } }
fn a(n: N) {
    let x = mk()
    x.fill(n)
}
fn b(n: N) -> int {
    let x = B { k: 1 }
    x.@F@(n)
}
fn main() {
    let mut n = N { id: 3 }
    a(n)
    println("${n.id} ${b(n)}")
}"#,
    ),
    (
        "free_ss",
        STD_NAMES,
        r#"struct P { a: string, b: string }
fn @F@(a: string, b: string) -> P { P { a: a, b: b } }
fn mk(l: string, r: string) -> P { @F@(l, r) }
fn main() {
    let p = mk("x", "y")
    println("${p.a} ${p.b}")
}"#,
    ),
    (
        "free_read",
        STD_NAMES,
        r#"fn @F@(a: string, n: int) -> string { "${a}${n}" }
fn mk(l: string, n: int) -> string { @F@(l, n) + l }
fn main() {
    let s = "x"
    println("${mk(s, 3)} ${s} ${@F@("q", 1)}")
}"#,
    ),
    (
        "free_mut",
        STD_NAMES,
        r#"struct D { xs: Vec<int> }
fn @F@(d: D, n: int) -> int { d.xs.push(n); d.xs.len() }
fn mk(d: D) -> int { @F@(d, 3) }
fn main() {
    let mut d = D { xs: [1] }
    println("${mk(d)} ${d.xs.len()}")
}"#,
    ),
];

/// One program: a single file `p.wj`, or a package.
struct Program {
    id: String,
    name: &'static str,
    /// `(path, text)`.
    files: Vec<(&'static str, String)>,
}

impl Program {
    fn is_package(&self) -> bool {
        self.files.len() > 1
    }

    fn text(&self) -> String {
        self.files
            .iter()
            .map(|(path, text)| format!("// {path}\n{text}"))
            .collect()
    }
}

/// Every template under the unique name (first) and under each clashing name.
fn corpus() -> Vec<Program> {
    let mut all = Vec::new();
    let mut add_files = |id: String, names: &[&'static str], files: &[(&'static str, String)]| {
        for name in std::iter::once(&UNIQUE).chain(names) {
            all.push(Program {
                id: id.clone(),
                name,
                files: files
                    .iter()
                    .map(|(path, text)| (*path, text.replace("@F@", name)))
                    .collect(),
            });
        }
    };
    let package = |types: &str, other: String, main: String| {
        let manifest = "[package]\nname = \"p\"\nversion = \"0.1.0\"\n".to_string();
        [
            ("wj.toml", manifest),
            ("src/types.wj", types.to_string()),
            ("src/other.wj", other),
            ("src/main.wj", main),
        ]
    };
    let public_types = "pub struct Doc { pub items: Vec<int> }\npub struct Node { pub id: int }\npub struct Holder { pub t: string, pub u: string }\n";
    let use_types = "use types::{Doc, Node, Holder}\n";
    for (site, method, decls, main) in SITES {
        let (uses, decls) = match decls
            .split_once('\n')
            .filter(|(first, _)| first.starts_with("use "))
        {
            Some((first, rest)) => (format!("{first}\n"), rest),
            None => (String::new(), *decls),
        };
        for (id, decl, used) in FUNCTIONS {
            let body = format!("{decls}\nfn main() {{\n    {main}\n    {used}\n}}\n");
            add_files(
                format!("{site}, free fn {id}"),
                &[method],
                &[("p.wj", format!("{uses}{TYPES}{decl}\n{body}"))],
            );
            if id.starts_with("mut") {
                let files = package(
                    public_types,
                    format!("{use_types}pub {decl}\n"),
                    format!("{uses}{use_types}use other::@F@\n{body}"),
                );
                add_files(
                    format!("{site}, free fn {id} of another file"),
                    &[method],
                    &files,
                );
            }
        }
        for (id, decl, used) in METHODS {
            let of_e = format!("struct E {{ k: int }}\nimpl E {{\n    {decl}\n}}\n");
            let body = format!("{decls}\nfn main() {{\n    {main}\n    {used}\n}}\n");
            add_files(
                format!("{site}, method {id}"),
                &[method],
                &[("p.wj", format!("{uses}{TYPES}{of_e}{body}"))],
            );
            if id.starts_with("mut") || *id == "read" {
                let of_e = format!(
                    "{use_types}pub struct E {{ pub k: int }}\nimpl E {{\n    pub {decl}\n}}\n"
                );
                let files = package(
                    public_types,
                    of_e,
                    format!("{uses}{use_types}use other::E\n{body}"),
                );
                add_files(
                    format!("{site}, method {id} of another file"),
                    &[method],
                    &files,
                );
            }
        }
    }
    for (id, closure, used) in CLOSURES {
        let program = format!("{TYPES}fn main() {{\n    let @F@ = {closure}\n    {used}\n}}\n");
        add_files(format!("closure {id}"), STD_NAMES, &[("p.wj", program)]);
    }
    for (id, names, template) in PROGRAMS {
        add_files(
            (*id).to_string(),
            names,
            &[("p.wj", format!("{template}\n"))],
        );
    }
    all
}

/// What the three consumers of a call link make of one program.
#[derive(Debug, Clone, PartialEq)]
struct Meaning {
    check: bool,
    interpreted: String,
    rust: String,
}

fn wj(dir: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_wj"))
        .args(args)
        .current_dir(dir)
        .output()
        .expect("wj runs");
    (
        out.status.success(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    )
}

fn meaning(p: &Program) -> Meaning {
    let tmp = tempfile::tempdir().expect("scratch dir");
    let dir = tmp.path();
    std::fs::create_dir(dir.join("src")).expect("src folder");
    for (path, text) in &p.files {
        std::fs::write(dir.join(path), text).expect("write program");
    }
    let (target, emitted) = if p.is_package() {
        (".", &["src/types.rs", "src/other.rs", "src/main.rs"][..])
    } else {
        ("p.wj", &["p.rs"][..])
    };
    let (check, _) = wj(dir, &["check", target]);
    let interpreted = if check {
        wj(dir, &["run", "--interpret", target]).1
    } else {
        String::new()
    };
    wj(
        dir,
        &["build", "--no-cargo", "--no-lint", target, "-o", "out"],
    );
    let rust: Vec<String> = emitted
        .iter()
        .filter_map(|f| std::fs::read_to_string(dir.join("out").join(f)).ok())
        .collect();
    let rust = if rust.len() == emitted.len() {
        canonical(&rust.join("\n\n"), p.name)
    } else {
        String::new()
    };
    Meaning {
        check,
        interpreted,
        rust,
    }
}

/// The generated Rust with the callee's name replaced by `@F@`, as a sorted list of items (their order and the blank lines between them follow the names).
fn canonical(rust: &str, name: &str) -> String {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let mut out = String::with_capacity(rust.len());
    let mut rest = rust;
    while let Some(at) = rest.find(name) {
        let before = rest[..at].chars().next_back();
        let after = rest[at + name.len()..].chars().next();
        out.push_str(&rest[..at]);
        out.push_str(
            if before.is_some_and(is_word) || after.is_some_and(is_word) {
                name
            } else {
                "@F@"
            },
        );
        rest = &rest[at + name.len()..];
    }
    out.push_str(rest);
    let mut items: Vec<&str> = out
        .split("\n\n")
        .map(|item| item.trim_matches('\n'))
        .filter(|item| !item.is_empty())
        .collect();
    items.sort_unstable();
    items.join("\n\n")
}

/// How the program under the clashing name differs from the reference (`reference` was read under the unique name).
fn differences(reference: &Meaning, clashing: &Meaning, name: &str) -> Vec<&'static str> {
    // other declarations of the program may have the clashing name too: both texts write every one of them `@F@`
    let same_rust = canonical(&reference.rust, name) == canonical(&clashing.rust, name);
    let mut found = Vec::new();
    if reference.check != clashing.check {
        found.push("wj check");
    } else if reference.interpreted != clashing.interpreted {
        found.push("interpreter");
    }
    if !same_rust {
        found.push("generated Rust");
    }
    found
}

#[test]
fn renaming_a_callee_changes_nothing() {
    let programs = corpus();
    let next = AtomicUsize::new(0);
    let meanings: Mutex<BTreeMap<usize, Meaning>> = Mutex::new(BTreeMap::new());
    let workers = std::thread::available_parallelism()
        .map_or(4, usize::from)
        .max(2);
    std::thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(p) = programs.get(i) else { return };
                let m = meaning(p);
                meanings.lock().unwrap().insert(i, m);
            });
        }
    });
    let meanings = meanings.into_inner().unwrap();
    let mut failures = Vec::new();
    let mut reference = &meanings[&0];
    for (i, p) in programs.iter().enumerate() {
        let m = &meanings[&i];
        if p.name == UNIQUE {
            reference = m;
            assert!(
                m.check && !m.interpreted.is_empty() && !m.rust.is_empty(),
                "the reference program of `{}` must pass, run and build:\n{}",
                p.id,
                p.text()
            );
            continue;
        }
        let found = differences(reference, m, p.name);
        if !found.is_empty() {
            failures.push(format!(
                "[{}] named `{}`: {} differ\n{}",
                p.id,
                p.name,
                found.join(" and "),
                p.text()
            ));
        }
    }
    assert!(programs.len() > 1000, "corpus shrank to {}", programs.len());
    assert!(
        failures.is_empty(),
        "{} of {} programs change their meaning with a callee's name:\n\n{}",
        failures.len(),
        programs.len(),
        failures.join("\n")
    );
}

/// The comparison sees each kind of difference, and only those.
#[test]
fn the_comparison_finds_planted_differences() {
    let good = Meaning {
        check: true,
        interpreted: "1\n".into(),
        rust: canonical("fn go() { v.remove(k) }\n\nfn zqx() {}\n", UNIQUE),
    };
    let renamed = |rust: &str| Meaning {
        check: true,
        interpreted: "1\n".into(),
        rust: canonical(rust, "remove"),
    };
    assert_eq!(
        differences(
            &good,
            &renamed("fn go() { v.remove(k) }\n\nfn remove() {}\n"),
            "remove"
        ),
        Vec::<&str>::new()
    );
    assert_eq!(
        differences(
            &good,
            &renamed("fn go() { v.remove(&mut k) }\n\nfn remove() {}\n"),
            "remove"
        ),
        ["generated Rust"]
    );
    let ok = renamed("fn go() { v.remove(k) }\n\nfn remove() {}\n");
    assert_eq!(
        differences(
            &good,
            &Meaning {
                check: false,
                ..ok.clone()
            },
            "remove"
        ),
        ["wj check"]
    );
    assert_eq!(
        differences(
            &good,
            &Meaning {
                interpreted: "2\n".into(),
                ..ok
            },
            "remove"
        ),
        ["interpreter"]
    );
    assert_eq!(
        canonical("removed remove_all remove", "remove"),
        "removed remove_all @F@"
    );
}
