//! The byte scanners behind two text lints (`linter::dollar_escape`, `linter::redundant_as_str`) and the source checks
//! next to them. A scanner has to tell strings, interpolations, chars and comments apart, so each table pairs a source
//! with the hits expected in it. An unterminated string or comment must end the scan, not run past the text.

use windjammer::linter::clone_use::receiver_is_used_again;
use windjammer::linter::trailing_return::{fix_source, TailReturn};
use windjammer::linter::{dollar_escape, redundant_as_str};
use windjammer::source_map::Location;

/// The letter after each `$${` the lint reports, in order.
fn dollar_hits(source: &str) -> String {
    dollar_escape::find(source)
        .into_iter()
        .map(|at| source[at + 3..].chars().next().expect("a letter follows"))
        .collect()
}

/// The character before each `.as_str()` the lint reports, in order.
fn as_str_hits(source: &str) -> String {
    redundant_as_str::find(source)
        .into_iter()
        .map(|at| {
            source[..at]
                .chars()
                .next_back()
                .expect("a receiver precedes")
        })
        .collect()
}

#[test]
fn an_escaped_dollar_is_found_in_strings_and_nowhere_else() {
    for (source, hits) in [
        // a division is not a comment, and a comment ends where it says
        (r#"let half = a / "$${b}""#, "b"),
        (r#"let s = "x" /* " */ + "$${b}""#, "b"),
        (r#"a /* c *// "$${b}""#, "b"),
        (r#"a /*/ "$${b}" */ + "$${c}""#, "c"),
        (r#"/** doc **/ let s = "$${b}""#, "b"),
        // chars: a quote in one does not open a string, and only a whole char is skipped
        ("let c = '\"'\nlet s = \"$${b}\"", "b"),
        ("let c = ['\\n', '\"']\nlet s = \"$${b}\"", "b"),
        (r#"['x'"$${b}"]"#, "b"),
        (r#"['\n'"'$${b}"]"#, "b"),
        // not a char: the string after it still counts
        (r#"let q = 'a"$${b}""#, "b"),
        (r#"let c = '\"$${b}""#, "b"),
        (r#"x = '\ab"$${b}""#, "b"),
        (r#"l: 'a "$${b}" 'c"#, "b"),
        // braces and a lone `$` in a string do not start an interpolation
        (r#""$5 {n} $${b}""#, "b"),
        (r#""$/{ $${b}""#, "b"),
        (r#""{" + "$${b}""#, "b"),
        (r#""}" + "$${b}""#, "b"),
        (r#""$${a}" + "$${b}""#, "ab"),
        // an interpolation ends at its own brace; its text is code
        (r#""${x}" + "$${b}""#, "b"),
        (r#""${f({ 1 })} $${b}""#, "b"),
        (r#""${g('"')} $${b}""#, "b"),
        (r#""${ f($${b}) }""#, ""),
        (r#""${g("$${b}")} $${c}""#, "c"),
        // code after a string is code
        (r#""a" + $${b}"#, ""),
        (r#""a ${ x } b" $${c}"#, ""),
    ] {
        assert_eq!(dollar_hits(source), hits, "{source}");
    }
}

#[test]
fn a_redundant_as_str_is_found_in_code_and_nowhere_else() {
    for (source, hits) in [
        ("let half = a / b.as_str()", "b"),
        ("a /* c *//b.as_str()", "b"),
        ("/**/ a.as_str()", "a"),
        ("/*/ b.as_str() */ c.as_str()", "c"),
        ("/** doc **/ b.as_str()", "b"),
        // chars and lone quotes
        ("'x'.as_str()", "'"),
        ("['\\n', '\"'].as_str()", "]"),
        ("&'a.as_str()", "a"),
        ("x = '\\ab.as_str()", "b"),
        ("let c = '\\.as_str()'", "\\"),
        ("'ab'\\.as_str()", "\\"),
        // a string ends at its own quote, whatever braces it holds
        (r#""$5 {n}".as_str()"#, "\""),
        (r#""{".as_str()"#, "\""),
        (r#""}".as_str()"#, "\""),
        // the text of an interpolation is part of the string, nested braces included
        (r#""${f({ 1 })}".as_str()"#, "\""),
        (r#""${ f({ 1 }) + ".as_str()" }""#, ""),
        (r#""${{ ".as_str()" }}""#, ""),
    ] {
        assert_eq!(as_str_hits(source), hits, "{source}");
    }
}

#[test]
fn unterminated_text_ends_the_scan() {
    for source in [
        "/*",
        "/**",
        "/* never closed",
        "/* never closed *",
        "// never closed",
        "\"",
        "\"never closed",
        "\"${never closed",
        "'",
        "'\\",
        "/",
        "$",
    ] {
        assert!(dollar_escape::find(source).is_empty(), "{source}");
        assert!(redundant_as_str::find(source).is_empty(), "{source}");
    }
}

#[test]
fn a_return_whose_value_starts_on_the_next_line_is_left_alone() {
    let tail = [TailReturn {
        location: Location {
            file: "t.wj".into(),
            line: 2,
            column: 5,
        },
        has_value: true,
    }];
    for (value, fixed) in [
        ("return 1", "1"),
        ("return \t1", "1"),
        ("return \n    1", "return \n    1"),
        ("return \r\n    1", "return \r\n    1"),
        ("return\n    1", "return\n    1"),
        ("return(1)", "return(1)"),
    ] {
        let around = |v: &str| format!("fn f() -> int {{\n    {v}\n}}\n");
        assert_eq!(
            fix_source(&around(value), &tail),
            around(fixed),
            "{value:?}"
        );
    }
}

#[test]
fn a_clone_is_judged_by_its_own_receiver_and_function() {
    let used_again = |source: &str| {
        let at = source.find("clone()").expect("the source has a clone");
        let line = source[..at].matches('\n').count() + 1;
        receiver_is_used_again(
            source,
            line,
            at - source[..at].rfind('\n').map_or(0, |n| n + 1) + 1,
        )
    };
    assert!(used_again("fn f() {\n    let x = a.clone()\n    g(a)\n}"));
    // a field of another value is not the local of the same name
    assert!(!used_again(
        "fn f() {\n    let x = b.a.clone()\n    g(a)\n}"
    ));
    // a clone outside any function, at the very start of the text
    assert!(!used_again("a.clone() a"));
    // a function type is not a function: the `if` after it is a block of `f`, and `a` is used after that block
    assert!(used_again("fn f() {\n    let h: fn(int) -> int = g;\n    if c {\n        k(a.clone())\n    }\n    k(a)\n}"));
}
