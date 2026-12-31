//! An `if` without `else` or a loop body that ends with a value is WJ0003 (rustc E0308), a call's value included,
//! in `wj check` and in both engines, before anything runs. `let _ =` and `return` say what the value is for; a `;`
//! after it says neither.

#[path = "common/scratch.rs"]
mod scratch;

fn wj(program: &str, tag: &str, args: &[&str]) -> (bool, String, String) {
    let dir = scratch::Scratch::new(tag);
    std::fs::write(dir.join("main.wj"), program).unwrap();
    let o = std::process::Command::new(env!("CARGO_BIN_EXE_wj"))
        .args(args)
        .arg("main.wj")
        .current_dir(dir.path())
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let after = std::fs::read_to_string(dir.join("main.wj")).unwrap();
    (
        o.status.success(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        ),
        after,
    )
}

/// `body` is refused at `value`, once, by `wj check` and by both engines, and nothing of it runs.
fn refused(tag: &str, body: &str, value: &str) {
    let program = program(body);
    let line = program[..program.find(value).expect("the value is in the program")]
        .lines()
        .count();
    for args in [
        &["check"][..],
        &["run", "--interpret"],
        &["run", "--compiled"],
    ] {
        let (ok, text, _) = wj(&program, tag, args);
        assert!(
            !ok && text.matches("error[WJ0003]").count() == 1 && text.contains(&format!("main.wj:{line}:")),
            "{tag}: `wj {}` did not refuse `{value}`:\n{text}",
            args.join(" ")
        );
        assert!(
            text.contains("nothing uses it")
                && text.contains(&format!(
                    "let _ = {}",
                    value.split_whitespace().next().unwrap()
                )),
            "{tag}:\n{text}"
        );
        assert!(!text.contains("started"), "{tag}: the program ran:\n{text}");
    }
}

fn program(body: &str) -> String {
    format!(
        "fn next(n: int) -> int {{ n + 1 }}\n\nfn risky(n: int) -> Result<int, string> {{ if n > 9 {{ Err(\"big\") }} else {{ Ok(n) }} }}\n\nfn main() {{\n    println(\"started\")\n    let mut n = 1\n    let mut seen: HashMap<int, int> = HashMap::new()\n    let mut list = [1, 2, 3]\n{body}\n    println(\"${{n}} ${{seen.len()}} ${{list.len()}}\")\n}}\n"
    )
}

#[test]
fn an_if_without_else_does_not_end_with_a_value() {
    refused(
        "if_match",
        "    if n == 1 {\n        match list.len() { 3 => 10, _ => 20 }\n    }",
        "match list.len()",
    );
    refused("if_quotes", "    if \"a\".starts_with('\"') || \"b\".contains('{') { n = 2 }\n    if n == 1 {\n        list.pop()\n    }", "list.pop()");
    refused(
        "if_call",
        "    if n == 1 {\n        next(n)\n    }",
        "next(n)\n    }",
    );
    refused(
        "if_insert",
        "    if n == 1 {\n        seen.insert(1, 1)\n    }",
        "seen.insert",
    );
    refused(
        "if_let",
        "    println(\"\")\n    if let Some(x) = list.pop() {\n        seen.insert(x, 1)\n    }",
        "seen.insert",
    );
}

#[test]
fn a_loop_body_does_not_end_with_a_value() {
    refused("loop_match", "    loop {\n        n += 1\n        if n > 3 { break }\n        match n { 2 => \"a\", _ => \"b\" }\n    }", "match n {");
}

#[test]
fn a_while_body_does_not_end_with_a_value() {
    refused(
        "while_call",
        "    while n < 3 {\n        n += 1\n        next(n)\n    }",
        "next(n)\n    }",
    );
    refused("while_branch", "    while n < list.len() {\n        if n == 1 {\n            list.remove(n)\n        } else {\n            n += 1\n        }\n    }", "list.remove(n)");
    refused(
        "while_let",
        "    while let Some(x) = list.pop() {\n        seen.insert(x, 1)\n    }",
        "seen.insert",
    );
}

#[test]
fn a_for_body_does_not_end_with_a_value() {
    refused(
        "for_insert",
        "    for i in 0..3 {\n        seen.insert(i, i)\n    }",
        "seen.insert",
    );
    refused(
        "for_result",
        "    for i in 0..3 {\n        risky(i)\n    }",
        "risky(i)",
    );
    refused(
        "for_semicolon",
        "    for i in 0..3 {\n        seen.insert(i, i);\n    }",
        "seen.insert",
    );
}

#[test]
fn a_block_that_ends_with_nothing_or_says_so_runs() {
    let body = "    if n == 1 { list.push(4) }
    if n == 2 { println(\"two\") }
    for i in 0..2 { seen.insert(i, i); println(\"${i}\"); }
    for i in 2..4 { let _ = seen.insert(i, i) }
    while n < 3 { n = next(n) }
    if let Some(x) = list.pop() { println(\"${x}\") }
    if n == 3 {
        match list.len() {
            0 => println(\"none\"),
            1 => { let _ = next(1) }
            _ => {}
        }
    }
    let kind = if n == 3 { \"three\" } else { \"other\" }
    println(kind)";
    let (ok, text, _) = wj(&program(body), "fine", &["run", "--verify"]);
    assert!(ok && text.contains("3 4 3"), "{text}");
}

/// A `match` that ends a loop body with one arm that has a value and one that has none is reported once, at that arm.
#[test]
fn a_match_with_one_valued_arm_is_reported_once() {
    let program = program("    for i in 0..3 {\n        match i % 2 {\n            0 => seen.insert(i, i),\n            _ => println(\"odd\"),\n        }\n    }");
    let (ok, text, _) = wj(&program, "arm", &["check"]);
    assert!(
        !ok && text.contains("write `{ let _ = seen.insert(i, i) }`"),
        "{text}"
    );
    assert_eq!(text.matches("error[WJ0003]").count(), 1, "{text}");
}

/// A `panic!` arm gives nothing and never ends: next to an arm with a value, only that arm is reported; next to an
/// arm with none, nothing is.
#[test]
fn a_panic_arm_has_no_value() {
    let valued = program("    for i in 0..3 {\n        match i % 2 {\n            0 => seen.insert(i, i),\n            _ => panic!(\"odd\"),\n        }\n    }");
    let got = reported(&valued, "panic_arm_valued");
    assert!(got.len() == 1 && got[0].ends_with("line 12"), "{got:?}");
    let unit = program("    for i in 0..1 {\n        match i % 2 {\n            0 => println(\"even\"),\n            _ => panic!(\"odd\"),\n        }\n    }");
    assert!(reported(&unit, "panic_arm_unit").is_empty());
    for args in [&["run", "--interpret"][..], &["run", "--compiled"]] {
        let (ok, text, _) = wj(&unit, "panic_arm_unit", args);
        assert!(ok && text.contains("even"), "`wj {}`:\n{text}", args.join(" "));
    }
}

/// `wj fix` writes `let _ =` where that is the only reading, in place of a `;` after the value too. It leaves a value
/// that `return` would also fit, and one that can hold an error.
#[test]
fn wj_fix_discards_what_can_only_be_discarded() {
    let before = "fn pick(n: int) -> int {\n    if n == 1 { match n { 1 => 10, _ => 20 } }\n    n\n}\n\nfn risky(n: int) -> Result<int, string> { Ok(n) }\n\nfn main() {\n    let mut seen: HashMap<int, int> = HashMap::new()\n    for i in 0..3 {\n        // the last word\n        seen.insert(i, i) // kept\n    }\n    for i in 0..3 { risky(i) }\n    for i in 3..5 { seen.insert(i, i); }\n    if seen.len() == 3 {\n        match seen.len() {\n            3 => pick(3),\n            _ => {}\n        }\n    }\n}\n";
    let after = before
        .replace(
            "seen.insert(i, i) // kept",
            "let _ = seen.insert(i, i) // kept",
        )
        .replace("3 => pick(3),", "3 => { let _ = pick(3) },")
        .replace("{ seen.insert(i, i); }", "{ let _ = seen.insert(i, i) }");
    let (_, text, fixed) = wj(before, "fix", &["fix"]);
    assert_eq!(fixed, after, "{text}");
    assert!(
        text.contains("main.wj:2: ")
            && text.contains("return match")
            && text.contains("main.wj:14: "),
        "{text}"
    );
}

/// An arm's body ends where the parser saw it end, not at the first `,` after `=>`: a turbofish, a call split over
/// lines, a comment and a last arm without a comma are all discarded whole, and the fixed program checks clean.
#[test]
fn wj_fix_discards_a_whole_arm_body() {
    let store = "struct Store {\n    n: int,\n}\n\nimpl Store {\n    fn get<K, V>(self, k: int) -> int {\n        k + self.n\n    }\n}\n\n";
    let arms = [
        ("0 => m.get::<int, string>(k),\n            _ => {}", "0 => { let _ = m.get::<int, string>(k) },\n            _ => {}"),
        ("0 => m.get::<int, Vec<string>>(\n                k,\n            ),\n            _ => {}", "0 => { let _ = m.get::<int, Vec<string>>(\n                k,\n            ) },\n            _ => {}"),
        ("0 => m.get::<int, string>(k) /* a, b => c */,\n            _ => {}", "0 => { let _ = m.get::<int, string>(k) } /* a, b => c */,\n            _ => {}"),
        ("1 => {}\n            _ => m.get::<int, string>(k)", "1 => {}\n            _ => { let _ = m.get::<int, string>(k) }"),
    ];
    for (n, (arm, discarded)) in arms.iter().enumerate() {
        let main = |a: &str| {
            format!("{store}fn main() {{\n    let m = Store {{ n: 1 }}\n    for k in 0..3 {{\n        match k {{\n            {a}\n        }}\n    }}\n}}\n")
        };
        let (_, text, fixed) = wj(&main(arm), &format!("arm{n}"), &["fix"]);
        assert_eq!(fixed, main(discarded), "arm {n}:\n{text}");
        let (ok, text, _) = wj(&fixed, &format!("arm{n}_fixed"), &["check"]);
        assert!(ok, "arm {n} after the fix:\n{text}");
    }
}

/// The `error[...]` lines of `wj check` and the lines they point at, with columns left out.
fn reported(program: &str, tag: &str) -> Vec<String> {
    let (_, text, _) = wj(program, tag, &["check"]);
    let lines: Vec<&str> = text.lines().collect();
    lines
        .iter()
        .enumerate()
        .filter(|(_, l)| l.starts_with("error["))
        .map(|(i, l)| {
            let at = lines
                .get(i + 1)
                .and_then(|n| n.split("main.wj:").nth(1))
                .and_then(|n| n.split(':').next())
                .unwrap_or("");
            format!("{l} at line {at}")
        })
        .collect()
}

/// An `if let` with a written `else`, even an empty one, is not an `if` without `else`; a written `match` whose last
/// arm is `_ => {}` is not an `if let`. What the parser made of the code decides, not how the code reads.
#[test]
fn only_an_if_let_without_else_is_an_if_without_else() {
    let called_if: Vec<(&str, String)> = [
        (
            "else_written",
            "    if let Some(x) = list.pop() { seen.insert(x, 1) } else { }",
        ),
        (
            "written_match",
            "    match list.pop() { Some(x) => { seen.insert(x, 1) } _ => {} }",
        ),
        ("guard_match", "    match { n > 0 => { 5 } _ => {} }"),
    ]
    .into_iter()
    .map(|(tag, body)| (tag, wj(&program(body), tag, &["check"]).1))
    .filter(|(_, text)| text.contains("without `else`"))
    .collect();
    assert!(
        called_if.is_empty(),
        "described as an `if` without `else`: {called_if:#?}"
    );
}

/// The same program with a comment before each `if` and `match` gets the same diagnostics.
#[test]
fn a_comment_before_if_or_match_changes_nothing() {
    let body = "    if n == 1 {\n        match list.pop() { Some(x) => seen.insert(x, 1), _ => {} }\n    }\n    if n == 2 {\n        match list.len() { 3 => 10, _ => 20 }\n    }\n    if n == 3 {\n        if let Some(x) = list.pop() { seen.insert(x, 1) }\n    }\n    if let Some(x) = list.pop() { seen.insert(x, 1) }";
    let plain = reported(&program(body), "plain");
    assert_eq!(plain.len(), 4, "{plain:?}");
    let commented = body
        .replace("if ", "/* c */ if ")
        .replace("match ", "/* c */ match ");
    assert_eq!(reported(&program(&commented), "commented"), plain);
}

/// A prelude name means the prelude's item only when nothing in the file declares or imports it: the program's own
/// `todo` gives a value, its own `panic` gives nothing, and a package's `Ok` says nothing the checker can see.
#[test]
fn the_program_and_its_imports_declare_before_the_prelude() {
    let own_todo =
        "fn todo() -> int { 1 }\n\nfn main() {\n    let c = true\n    if c { todo() }\n}\n";
    assert_eq!(
        reported(own_todo, "own_todo").len(),
        1,
        "the program's `todo` returns `int`"
    );
    let own_panic = "fn panic(msg: string) {}\n\nfn main() {\n    let c = true\n    if c { panic(\"x\") }\n    println(\"done\")\n}\n";
    let (ok, text, _) = wj(own_panic, "own_panic", &["run", "--interpret"]);
    assert!(
        ok && text.contains("done"),
        "the program's `panic` returns nothing:\n{text}"
    );
    let own_valued_panic =
        "fn panic(msg: string) -> int { 1 }\n\nfn main() {\n    let c = true\n    if c { panic(\"x\") }\n}\n";
    let got = reported(own_valued_panic, "own_valued_panic");
    assert!(
        got.len() == 1 && got[0].ends_with("line 5"),
        "the program's `panic` returns `int`, the prelude's never returns: {got:?}"
    );
    let imported = "use other::Ok\n\nfn main() {\n    let c = true\n    if c { Ok(1) }\n}\n";
    assert!(
        reported(imported, "imported_ok").is_empty(),
        "an imported `Ok` is not the prelude's"
    );
    let unimported = imported.replace("use other::Ok\n\n", "");
    assert_eq!(
        reported(&unimported, "unimported_ok").len(),
        1,
        "without the import, `Ok(1)` is the prelude's `Result`"
    );
    let prelude = "fn main() {\n    let c = true\n    let n = 2\n    if c { Ok(1) }\n    if c { panic(\"x\") }\n    if c { \"a ${n}\" }\n}\n";
    let got = reported(prelude, "prelude");
    assert!(
        got.len() == 2 && got[0].ends_with("line 4") && got[1].ends_with("line 6"),
        "{got:?}"
    );
}
