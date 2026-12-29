//! Unit tests for [`super`] (`lookup_walk`): the answers kept for an import cycle do not depend on the order the lookups
//! are asked in, and the work stays linear in the size of the program (docs/design/resolve-lookup-memo.md).

use super::tests::{parsed, resolved_again, ring};
use super::*;
use crate::resolve::paths::found_to_res;
use crate::resolve::{resolve_program, ParsedFile, Reason, Res, ResolvedProgram};

/// Resolve modules given as (path, source) under a root that starts with `root` and declares each of them.
fn program_under(root: &str, mods: &[(&str, &str)]) -> ResolvedProgram<'static> {
    let mut src: String = mods.iter().map(|(m, _)| format!("mod {m}\n")).collect();
    src.push_str(root);
    src.push_str("fn main() { }\n");
    let mut files: Vec<ParsedFile<'static>> = vec![parsed(&[], &src)];
    files.extend(mods.iter().map(|(m, src)| parsed(&[*m], src)));
    resolve_program(&files)
}

fn program(mods: &[(&str, &str)]) -> ResolvedProgram<'static> {
    program_under("", mods)
}

fn module(c: &Collected<'_>, name: &str) -> DefId {
    match name {
        "" => c.root,
        _ => c.defs.find_one(name).expect("module"),
    }
}

fn paths_of(c: &Collected<'_>, found: &[Found]) -> Vec<String> {
    let mut out: Vec<String> = found
        .iter()
        .map(|f| match f {
            Found::Def(d) => c.defs.get(*d).path.clone(),
            Found::External(p) => p.join("::"),
        })
        .collect();
    out.sort();
    out
}

/// The paths of what `name` means in `module` (`""` is the root), sorted.
fn paths(c: &Lookups<'_, '_>, module_name: &str, name: &str, ns: Ns) -> Vec<String> {
    paths_of(c, &c.lookup(module(c, module_name), name, ns))
}

type Question<'q> = (&'q str, &'q str, Ns);

/// Every order of `0..n` (Heap's algorithm).
fn permutations(n: usize) -> Vec<Vec<usize>> {
    let mut order: Vec<usize> = (0..n).collect();
    let mut counters = vec![0usize; n];
    let mut all = vec![order.clone()];
    let mut i = 0;
    while i < n {
        if counters[i] < i {
            order.swap(if i % 2 == 0 { 0 } else { counters[i] }, i);
            all.push(order.clone());
            counters[i] += 1;
            i = 0;
        } else {
            counters[i] = 0;
            i += 1;
        }
    }
    all
}

/// Ask every question alone, with nothing kept. Then ask all of them in each of `orders`, starting with nothing kept,
/// and once more from what is kept by then: every answer must be the one it had alone. Returns the answers.
fn answers_in_every_order(
    what: &str,
    c: &Collected<'_>,
    asked: &[Question<'_>],
    orders: &[Vec<usize>],
) -> Vec<Vec<Found>> {
    let ask = |lookups: &Lookups<'_, '_>, i: usize| {
        lookups.lookup(module(c, asked[i].0), asked[i].1, asked[i].2)
    };
    let alone: Vec<Vec<Found>> = (0..asked.len()).map(|i| ask(&Lookups::new(c), i)).collect();
    for order in orders {
        let lookups = Lookups::new(c);
        for pass in ["first", "repeated"] {
            for &i in order {
                let (found, (m, name, ns)) = (ask(&lookups, i), asked[i]);
                assert!(
                    same_answer(&found, &alone[i]),
                    "{what}: `{name}` ({ns:?}) in `{m}` is {found:?}, and {:?} when asked alone; {pass} lookup of the \
                     order {:?}",
                    alone[i],
                    order.iter().map(|&j| asked[j]).collect::<Vec<_>>()
                );
            }
        }
    }
    alone
}

/// The root globs `n`, then `s`. `n` globs `d`; `d` imports `g` by name from `k` and globs `e`; `k` globs `d` and `f`;
/// `s` globs `k`; `e` and `f` define `g`. The cycle of `d` and `k` is met at `d` (through `n`) before `k` (through `s`).
// Must-fail: keep the answer of a lookup that was cut inside its cycle, or use an answer that depends on its start
// inside of a lookup it met, and `g` of a module depends on which of the others was asked before it.
#[test]
fn a_cycle_through_a_named_import_answers_every_module_the_same_in_every_lookup_order() {
    let rp = program_under(
        "use crate::n::*\nuse crate::s::*\n",
        &[
            ("n", "use crate::d::*\n"),
            ("d", "use crate::k::g\nuse crate::e::*\n"),
            ("e", "pub fn g() { }\n"),
            ("k", "use crate::d::*\nuse crate::f::*\n"),
            ("f", "pub fn g() { }\n"),
            ("s", "use crate::k::*\n"),
        ],
    );
    let c = &Lookups::new(&rp.collected);
    let asked = ["", "n", "d", "e", "k", "f", "s"].map(|m| (m, "g", Ns::Value));
    let orders = permutations(asked.len());
    assert_eq!(orders.len(), 5040);
    answers_in_every_order("seven modules", c, &asked, &orders);
    assert_eq!(paths(c, "e", "g", Ns::Value), ["e::g"]);
    assert_eq!(paths(c, "f", "g", Ns::Value), ["f::g"]);
    for (m, _, _) in asked.iter().filter(|(m, _, _)| *m != "e") {
        let found = paths(c, m, "g", Ns::Value);
        assert!(
            found.contains(&"f::g".to_string()),
            "`g` in `{m}`: {found:?}"
        );
    }
}

/// Small import cycles through a name, each with a second source of that name. What the name means in them is not said
/// here, only that it does not depend on the order.
// Must-fail: use an answer that depends on its start inside of a lookup it met, and the first program is red.
#[test]
fn small_cycles_through_a_named_import_answer_the_same_in_every_lookup_order() {
    let e = ("e", "pub fn g() { }\n");
    let programs: [(&str, Vec<(&str, &str)>); 5] = [
        (
            "a glob and a named import of the same module",
            vec![
                ("m", "use crate::q::*\nuse crate::f::*\n"),
                ("q", "use crate::m::g\nuse crate::m::*\nuse crate::e::*\n"),
                e,
                ("f", "pub fn g() { }\n"),
            ],
        ),
        (
            "an outside glob in the cycle",
            vec![
                ("m", "use crate::q::g\nuse crate::e::*\n"),
                ("q", "use crate::m::*\nuse std::collections::*\n"),
                e,
            ],
        ),
        (
            "an item of a child module in the cycle",
            vec![
                ("m", "use crate::q::g\nuse crate::e::*\n"),
                (
                    "q",
                    "use crate::m::*\npub mod sub {\n    pub fn g() { }\n}\n",
                ),
                e,
            ],
        ),
        (
            "two modules that import the name from each other",
            vec![
                ("m", "use crate::q::g\nuse crate::e::*\n"),
                ("q", "use crate::m::g\nuse crate::f::*\n"),
                e,
                ("f", "pub fn g() { }\n"),
            ],
        ),
        (
            "an import of a name that only its own module brings in",
            vec![
                ("m", "use crate::q::g\nuse crate::e::*\n"),
                ("q", "use crate::m::*\n"),
                e,
            ],
        ),
    ];
    for (what, mods) in &programs {
        let rp = program(mods);
        let asked = ["", "m", "q", "e"].map(|m| (m, "g", Ns::Value));
        answers_in_every_order(what, &rp.collected, &asked, &permutations(asked.len()));
    }
}

// Must-fail: let an answer hold an outside name beside a definition (`distinct` in lookup.rs).
#[test]
fn a_named_import_of_the_root_that_globs_its_module_finds_the_other_glob() {
    // the root globs `a`, then `b`, which defines `g`; `a` imports `g` from the root. The import that is cut is not an
    // answer of its own (the outside path `crate::g`) beside the definition
    let rp = program_under(
        "use crate::a::*\nuse crate::b::*\n",
        &[
            ("a", "use crate::g\nfn h() { g() }\n"),
            ("b", "pub fn g() { }\n"),
        ],
    );
    let c = &Lookups::new(&rp.collected);
    let asked = [("", "g", Ns::Value), ("a", "g", Ns::Value)];
    answers_in_every_order("through the root", c, &asked, &permutations(2));
    assert_eq!(paths(c, "", "g", Ns::Value), ["b::g"]);
    assert_eq!(paths(c, "a", "g", Ns::Value), ["b::g"]);
}

// Must-fail: let an answer hold an outside name beside a definition (`distinct` in lookup.rs).
#[test]
fn an_import_a_module_does_not_have_is_not_excused_by_an_outside_glob_beside_it() {
    // `a` in `m` is the program's module, and `std::path::a` for all the resolver knows: only the first counts
    let rp = program(&[
        ("a", "pub fn f() { }\n"),
        ("k", "use std::path::*\n"),
        (
            "m",
            "use crate::*\nuse crate::k::*\nuse a::f\nuse a::missing\n",
        ),
    ]);
    let bad: Vec<&str> = rp
        .report
        .diagnostics
        .iter()
        .map(|d| d.message.as_str())
        .collect();
    assert_eq!(bad, ["unresolved import `a::missing`"]);
}

// Must-fail: keep the answer of a lookup that was cut inside its cycle.
#[test]
fn a_cycle_that_grows_through_an_item_of_a_child_module_answers_the_same_in_every_lookup_order() {
    // `m` globs the alias `q::T`, which `q` has only through its child module (ADR-0040) and which names `W` as `w` sees
    // it, through its glob of `m`: until the alias is found, `W` in `w` and `T` in `q` are not in one cycle
    let rp = program(&[
        ("m", "use crate::q::T::*\nuse crate::e::*\n"),
        (
            "q",
            "use crate::m::*\npub mod sub {\n    pub type T = crate::w::W\n}\n",
        ),
        ("w", "use crate::m::*\n"),
        ("e", "pub enum W { A }\n"),
    ]);
    let c = &Lookups::new(&rp.collected);
    let expected: [(Question<'_>, &[&str]); 5] = [
        (("m", "A", Ns::Value), &["e::W::A"]),
        (("w", "W", Ns::Type), &["e::W"]),
        (("q", "T", Ns::Type), &["q::sub::T"]),
        (("m", "T", Ns::Type), &[]),
        (("m", "W", Ns::Type), &["e::W"]),
    ];
    let asked = expected.map(|(question, _)| question);
    answers_in_every_order("a growing cycle", c, &asked, &permutations(asked.len()));
    for ((m, name, ns), found) in expected {
        assert_eq!(paths(c, m, name, ns), found, "`{name}` in {m}");
    }
}

// Must-fail: compare outside names by their text and run a cycle until it settles, without a limit, and it never ends.
#[test]
fn an_import_named_like_the_start_of_its_own_path_has_an_answer() {
    // `a` starts at itself or at `std::a`, so its answer can be a longer path each time the cycle is run again
    let rp = program(&[("m", "use a::a\nuse std::a\n")]);
    let c = &Lookups::new(&rp.collected);
    let asked = [("m", "a", Ns::Type), ("", "a", Ns::Type)];
    let found = answers_in_every_order("a path through itself", c, &asked, &permutations(2));
    assert!(
        is_outside(&found[0]) && found[0].iter().all(|f| matches!(f, Found::External(_))),
        "{found:?}"
    );
}

// Must-fail: take `skip_outside_globs` or `explicit_only` out of what an answer is kept under.
#[test]
fn an_answer_kept_under_one_setting_is_not_given_under_the_other() {
    let rp = program(&[
        ("a", "use std::test::*\n"),
        ("q", "pub mod sub {\n    pub fn g() { }\n}\n"),
    ]);
    let c = &rp.collected;
    for order in [[false, true], [true, false]] {
        let lookups = Lookups::new(c);
        for skip in order {
            // the module position of a path from `crate` asks no outside glob
            let mut walk = Walk::new();
            walk.skip_outside_globs = skip;
            let found = lookups.lookup_in_module(module(c, "a"), "helpers", Ns::Type, &mut walk);
            let expected: &[&str] = if skip { &[] } else { &["std::test::helpers"] };
            assert_eq!(
                paths_of(c, &found),
                expected,
                "skip_outside_globs {skip}, of {order:?}"
            );
        }
        for explicit in order {
            let mut walk = if explicit {
                Walk::explicit_only()
            } else {
                Walk::new()
            };
            let found = lookups.lookup_in_module(module(c, "q"), "g", Ns::Value, &mut walk);
            let expected: &[&str] = if explicit { &[] } else { &["q::sub::g"] };
            assert_eq!(
                paths_of(c, &found),
                expected,
                "explicit_only {explicit}, of {order:?}"
            );
        }
    }
}

// Must-fail: let `Walk::alone` start without `explicit_only` or without the key's `skip_outside_globs`.
#[test]
fn a_walk_of_its_own_keeps_the_setting_it_was_asked_under() {
    // `m` and `q` are a cycle through a name, so `g` in `m` is walked from its own start. The child item counts only
    // while the implicit re-export rule is on
    let rp = program(&[
        ("m", "use crate::q::g\nuse crate::e::*\n"),
        (
            "q",
            "use crate::m::*\npub mod sub {\n    pub fn g() { }\n}\n",
        ),
        ("e", "pub fn g() { }\n"),
    ]);
    let c = &rp.collected;
    for (mut walk, expected) in [(Walk::new(), "q::sub::g"), (Walk::explicit_only(), "e::g")] {
        let found = Lookups::new(c).lookup_in_module(module(c, "m"), "g", Ns::Value, &mut walk);
        assert_eq!(paths_of(c, &found), [expected]);
    }
    // `a` and `b` glob each other and `a` globs `d`, which globs std; the child item of `a` counts only when no outside
    // glob answers
    let rp = program(&[
        (
            "a",
            "use crate::b::*\nuse crate::d::*\npub mod sub {\n    pub struct H { n: int }\n}\n",
        ),
        ("b", "use crate::a::*\n"),
        ("d", "use std::collections::*\n"),
    ]);
    let c = &rp.collected;
    for (skip, expected) in [(false, "std::collections::H"), (true, "a::sub::H")] {
        let mut walk = Walk::new();
        walk.skip_outside_globs = skip;
        let found = Lookups::new(c).lookup_in_module(module(c, "a"), "H", Ns::Type, &mut walk);
        assert_eq!(paths_of(c, &found), [expected]);
    }
}

// Must-fail, this one and the next two: keep the answer of a lookup that was cut inside its cycle.
#[test]
fn two_globs_into_a_ring_stay_ambiguous_from_every_member() {
    // `a`, `b` and `c` are a ring; `a` also globs `x` and `c` also globs `y`, and each of those defines `g`
    let rp = program(&[
        ("a", "use crate::b::*\nuse crate::x::*\n"),
        ("b", "use crate::c::*\nfn h() -> int { g() }\n"),
        ("c", "use crate::a::*\nuse crate::y::*\n"),
        ("x", "pub fn g() -> int { 1 }\n"),
        ("y", "pub fn g() -> int { 2 }\n"),
    ]);
    let c = &Lookups::new(&rp.collected);
    for m in ["a", "b", "c"] {
        let found = paths(c, m, "g", Ns::Value);
        assert_eq!(found, ["x::g", "y::g"], "`g` in {m}");
    }
    assert_eq!(
        rp.report.ambiguous, 1,
        "the call `g()` in b: {:?}",
        rp.report.diagnostics
    );
}

#[test]
fn an_item_of_a_ring_member_hides_its_globs_and_one_definition_reached_twice_is_one_answer() {
    let rp = program(&[
        ("a", "use crate::b::*\nuse crate::x::*\n"),
        (
            "b",
            "use crate::c::*\nuse crate::x::*\npub fn g() -> int { 0 }\n",
        ),
        ("c", "use crate::a::*\n"),
        ("x", "pub fn g() -> int { 1 }\npub fn k() -> int { 2 }\n"),
    ]);
    let c = &Lookups::new(&rp.collected);
    assert_eq!(paths(c, "b", "g", Ns::Value), ["b::g"]);
    for m in ["a", "c"] {
        let found = paths(c, m, "g", Ns::Value);
        assert_eq!(found, ["b::g", "x::g"], "`g` in {m}");
    }
    for m in ["a", "b", "c"] {
        assert_eq!(paths(c, m, "k", Ns::Value), ["x::k"], "`k` in {m}");
    }
}

/// The name asked for is not a prelude name: a glob of a module outside the program never takes one of those (the
/// control below).
#[test]
fn a_ring_with_outside_globs_answers_one_outside_name_from_every_member() {
    let one = program(&[
        ("a", "use crate::b::*\nuse std::map::*\n"),
        ("b", "use crate::a::*\n"),
    ]);
    for m in ["a", "b"] {
        assert_eq!(
            paths(&Lookups::new(&one.collected), m, "OrderedMap", Ns::Type),
            ["std::map::OrderedMap"],
            "from {m}"
        );
    }
    // with a glob in each, which of the two names a member gives is not said, but it is never an ambiguity
    let two = program(&[
        ("a", "use crate::b::*\nuse std::map::*\n"),
        ("b", "use crate::a::*\nuse std::fmt::*\n"),
    ]);
    let c = &Lookups::new(&two.collected);
    for m in ["a", "b"] {
        let found = c.lookup(module(c, m), "OrderedMap", Ns::Type);
        let res = found_to_res(found, "OrderedMap");
        assert!(
            matches!(res, Res::Unresolved(Reason::External(_))),
            "from {m}: {res:?}"
        );
    }
}

#[test]
fn control_a_prelude_name_through_a_ring_with_an_outside_glob_is_left_to_the_prelude() {
    assert!(crate::resolve::prelude::is_prelude_type("HashMap"));
    let rp = program(&[
        ("a", "use crate::b::*\nuse std::collections::*\n"),
        ("b", "use crate::a::*\n"),
    ]);
    for m in ["a", "b"] {
        let c = &Lookups::new(&rp.collected);
        assert!(paths(c, m, "HashMap", Ns::Type).is_empty(), "from {m}");
    }
}

/// Up to six modules that import `g` and each other by glob, by name and by longer paths, some from the root and some
/// from outside of the program.
fn seeded_program(state: &mut u64) -> Vec<(String, String)> {
    let mut below = |n: usize| {
        *state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((*state >> 33) % n as u64) as usize
    };
    let n = 2 + below(5);
    let mut mods = Vec::new();
    for i in 0..n {
        let mut src = String::new();
        for _ in 0..below(4) {
            let (m, o) = (below(n), below(n));
            src.push_str(&match below(12) {
                0..=3 => format!("use crate::m{m}::*\n"),
                4 => format!("use m{m}::*\n"),
                5..=6 => format!("use crate::m{m}::g\n"),
                7 => "use crate::g\n".to_string(),
                8 => "use std::q::*\n".to_string(),
                9 => format!("use crate::m{m}::m{o}::g\n"),
                10 => format!("use m{m}::m{o}::*\n"),
                _ => "use crate::*\n".to_string(),
            });
        }
        if below(4) == 0 {
            src.push_str("pub fn g() { }\n");
        }
        mods.push((format!("m{i}"), src));
    }
    mods
}

// Must-fail: keep the answer of a lookup that was cut inside its cycle, or use an answer that depends on its start
// inside of a lookup it met.
#[test]
fn seeded_programs_answer_every_module_the_same_in_every_lookup_order() {
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let mut found_in = 0;
    for round in 0..300 {
        let mods = seeded_program(&mut state);
        let mods: Vec<(&str, &str)> = mods.iter().map(|(m, s)| (m.as_str(), s.as_str())).collect();
        let rp = program(&mods);
        let asked: Vec<Question<'_>> = std::iter::once("")
            .chain(mods.iter().map(|(m, _)| *m))
            .map(|m| (m, "g", Ns::Value))
            .collect();
        // each module first, forwards and backwards
        let orders: Vec<Vec<usize>> = (0..2 * asked.len())
            .map(|turn| {
                let mut order: Vec<usize> = (0..asked.len()).collect();
                order.rotate_left(turn % asked.len());
                if turn >= asked.len() {
                    order.reverse();
                }
                order
            })
            .collect();
        let what = format!("program {round} {mods:?}");
        let alone = answers_in_every_order(&what, &rp.collected, &asked, &orders);
        found_in += usize::from(alone.iter().any(|found| !found.is_empty()));
    }
    assert!(found_in > 150, "only {found_in} of 300 programs have a `g`");
}

/// The lookups computed to resolve a root that globs a ring of `n` modules, after a check that every member has the
/// right answers.
fn ring_work(n: usize) -> u64 {
    let rp = resolve_program(&ring(n));
    let c = &resolved_again(&rp);
    let work = c.memo.computed.get();
    let last = format!("m{}::only_in_last", n - 1);
    for m in (0..n).map(|i| format!("m{i}")) {
        assert_eq!(
            paths(c, &m, "only_in_last", Ns::Value),
            [last.as_str()],
            "from {m}"
        );
        assert!(
            paths(c, &m, "in_nobody", Ns::Value).is_empty(),
            "`in_nobody` in {m}"
        );
    }
    work
}

// Must-fail: keep only the head of a cycle and the ring of 8 takes 102 lookups, 3.6 times the ring of 4; keep nothing
// and the work is factorial.
#[test]
fn doubling_a_ring_of_glob_imports_doubles_the_work() {
    // measured: 17, 33 and 65 lookups
    let mut half = ring_work(4);
    for n in [8, 16] {
        let work = ring_work(n);
        assert!(
            work <= 2 * half + 8,
            "{work} lookups for a ring of {n} modules, {half} for half of it"
        );
        half = work;
    }
}

/// A chain of diamonds under a module `t`: each level has `a` and `b`, which both glob `c`; `c` globs `h`, which imports
/// `g` from `c` by name (a cycle on every level), and the `a` and `b` of the next level. The last `c` globs `z`, which
/// defines `g`. There are `2^levels` paths from `t` to `z`.
fn diamond_chain(levels: usize) -> ResolvedProgram<'static> {
    let mut mods: Vec<(String, String)> = vec![
        ("t".into(), "use crate::a1::*\nuse crate::b1::*\n".into()),
        ("z".into(), "pub fn g() { }\n".into()),
    ];
    for i in 1..=levels {
        let below = match i + 1 {
            next if next <= levels => format!("use crate::a{next}::*\nuse crate::b{next}::*\n"),
            _ => "use crate::z::*\n".to_string(),
        };
        mods.push((format!("a{i}"), format!("use crate::c{i}::*\n")));
        mods.push((format!("b{i}"), format!("use crate::c{i}::*\n")));
        mods.push((format!("c{i}"), format!("use crate::h{i}::*\n{below}")));
        mods.push((format!("h{i}"), format!("use crate::c{i}::g\n")));
    }
    let mods: Vec<(&str, &str)> = mods.iter().map(|(m, s)| (m.as_str(), s.as_str())).collect();
    program(&mods)
}

// Must-fail: keep nothing, and the work doubles with every level or worse.
#[test]
fn a_chain_of_diamonds_with_a_cycle_on_every_level_is_resolved_in_linear_work() {
    for levels in [5, 10, 20] {
        let rp = diamond_chain(levels);
        let c = &Lookups::new(&rp.collected);
        assert_eq!(paths(c, "t", "g", Ns::Value), ["z::g"], "{levels} levels");
        // measured: 15 a level and 3
        let from_the_top = c.memo.computed.get();
        for m in (1..=levels).flat_map(|i| ["a", "b", "c", "h"].map(|m| format!("{m}{i}"))) {
            assert_eq!(
                paths(c, &m, "g", Ns::Value),
                ["z::g"],
                "{m} of {levels} levels"
            );
        }
        // measured: 21 a level and 3
        let from_everywhere = c.memo.computed.get();
        let bounds = ((16 * levels + 16) as u64, (24 * levels + 16) as u64);
        assert!(
            from_the_top <= bounds.0 && from_everywhere <= bounds.1,
            "{levels} levels: {from_the_top} lookups for `g` in t and {from_everywhere} for `g` in every module (bounds \
             {bounds:?})"
        );
    }
}

/// The lookups computed to resolve a module `hub` that globs `k` sibling modules the way sibling files are named
/// (`use m1::*`, found through the root) and calls the function of each, and one that nothing has. The first name of each
/// path is looked up in `hub` itself, through its other globs.
fn hub_work(k: usize) -> u64 {
    let mut hub: String = (0..k).map(|i| format!("use m{i}::*\n")).collect();
    let calls: String = (0..k).map(|i| format!("    f{i}()\n")).collect();
    hub.push_str(&format!("pub fn run() {{\n{calls}    missing()\n}}\n"));
    let mut mods: Vec<(String, String)> = (0..k)
        .map(|i| (format!("m{i}"), format!("pub fn f{i}() {{ }}\n")))
        .collect();
    mods.push(("hub".into(), hub));
    let mods: Vec<(&str, &str)> = mods.iter().map(|(m, s)| (m.as_str(), s.as_str())).collect();
    let rp = program(&mods);
    let c = &resolved_again(&rp);
    let work = c.memo.computed.get();
    for i in 0..k {
        let (name, path) = (format!("f{i}"), format!("m{i}::f{i}"));
        assert_eq!(paths(c, "hub", &name, Ns::Value), [path], "{k} globs");
    }
    work
}

// Must-fail: keep nothing, and the work is factorial in the globs.
#[test]
fn a_module_with_many_sibling_globs_is_resolved_in_quadratic_work() {
    let (half, whole) = (hub_work(8), hub_work(16));
    // quadratic is 4 times
    assert!(
        whole <= 5 * half,
        "{half} lookups for 8 globs and {whole} for 16"
    );
}
