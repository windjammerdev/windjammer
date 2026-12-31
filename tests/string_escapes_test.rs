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
//! Gate: a backslash escape means what the specification lists, or the program is refused (SPEC-LEX-008, 009, 010, 011,
//! 016). `"\xFF"` used to be the text `xFF` and `"\d"` the text `d`, in every engine and with no diagnostic.
//!
//! - every character after a backslash, in every kind of literal, against a table written from the specification;
//! - the position and the wording of the refusal;
//! - `wj check`, the interpreter and the builds for Rust, Go and JavaScript refuse the same program;
//! - the listed escapes give the same bytes in every engine, and the Rust text is pinned.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use tempfile::TempDir;
use windjammer::lexer::{Lexer, StringPart, Token};
use windjammer::parser::Parser;

const WJ: &str = env!("CARGO_BIN_EXE_wj");

/// SPEC-LEX-008, 009, 011 and 016, by hand: what `\c` denotes in a string or in a char literal.
fn listed(c: char, in_char: bool) -> Option<char> {
    match c {
        'n' => Some('\u{a}'),
        't' => Some('\u{9}'),
        'r' => Some('\u{d}'),
        '0' => Some('\u{0}'),
        '\\' | '"' | '\'' => Some(c),
        '$' | '{' if !in_char => Some(c),
        _ => None,
    }
}

/// Every printable ASCII character, some white space, and characters outside ASCII.
fn escaped_characters() -> Vec<char> {
    let mut all: Vec<char> = (' '..='~').collect();
    all.extend(['\n', '\t', 'é', '日', '😀']);
    all
}

fn first_token(source: &str) -> Token {
    Lexer::new(source).tokenize_with_locations().remove(0).token
}

fn parse_error(source: &str) -> Option<String> {
    let tokens = Lexer::new(source).tokenize_with_locations();
    Parser::new_with_source(tokens, "t.wj".to_string(), source.to_string())
        .parse()
        .err()
}

#[test]
fn an_escape_is_listed_or_refused_in_a_string() {
    for c in escaped_characters() {
        let token = first_token(&format!("\"a\\{c}b\""));
        match listed(c, false) {
            Some(value) => assert_eq!(token, Token::StringLiteral(format!("a{value}b")), "`\\{c}`"),
            None => assert!(
                matches!(token, Token::Invalid(_)),
                "`\\{c}` was read as {token:?}"
            ),
        }
    }
}

#[test]
fn an_escape_is_listed_or_refused_in_a_char() {
    for c in escaped_characters() {
        let token = first_token(&format!("'\\{c}'"));
        match listed(c, true) {
            Some(value) => assert_eq!(token, Token::CharLiteral(value), "`\\{c}`"),
            None => assert!(
                matches!(token, Token::Invalid(_)),
                "`\\{c}` was read as {token:?}"
            ),
        }
    }
}

#[test]
fn an_escape_is_listed_or_refused_beside_an_interpolation() {
    for c in escaped_characters() {
        let token = first_token(&format!("\"${{x}}\\{c}b\""));
        match listed(c, false) {
            Some(value) => {
                let Token::InterpolatedString(parts) = token else {
                    panic!("`\\{c}` gave {token:?}")
                };
                assert_eq!(
                    parts[1],
                    StringPart::Literal(format!("{value}b")),
                    "`\\{c}`"
                );
            }
            None => assert!(
                matches!(token, Token::Invalid(_)),
                "`\\{c}` was read as {token:?}"
            ),
        }
    }
}

/// Text on both sides of the literal, so that its place in the program is the only thing that changes.
const PLACES: &[(&str, &str, &str)] = &[
    ("an argument", "fn main() {\n    println(\"", "\")\n}\n"),
    (
        "a constant",
        "const K: string = \"",
        "\"\nfn main() {\n    println(K)\n}\n",
    ),
    (
        "a pattern",
        "fn f(s: string) -> int {\n    match s {\n        \"",
        "\" => 1,\n        _ => 0,\n    }\n}\n",
    ),
    (
        "a nested string",
        "fn main() {\n    println(\"${\"",
        "\".len()}\")\n}\n",
    ),
    (
        "a nested argument",
        "fn f(s: string) -> string { s }\nfn main() {\n    println(\"n ${f(\"",
        "\")}\")\n}\n",
    ),
    ("a char", "fn main() {\n    let c = '", "'\n}\n"),
    (
        "a char pattern",
        "fn f(c: char) -> int {\n    match c {\n        '",
        "' => 1,\n        _ => 0,\n    }\n}\n",
    ),
    (
        "a nested char",
        "fn main() {\n    println(\"${'",
        "'}\")\n}\n",
    ),
];

#[test]
fn a_bad_escape_is_refused_at_its_backslash_wherever_the_literal_stands() {
    for (place, before, after) in PLACES {
        for bad in [
            "\\xFF",
            "\\x41",
            "\\x4",
            "\\xZZ",
            "\\x",
            "\\q",
            "\\u{zz}",
            "\\u{}",
            "\\u{110000}",
            "\\u{d800}",
            "\\u{1234567}",
            "\\u00e9",
        ] {
            let source = format!("{before}{bad}{after}");
            let line = before.matches('\n').count() + 1;
            let column = before.rsplit('\n').next().unwrap().chars().count() + 1;
            let error =
                parse_error(&source).unwrap_or_else(|| panic!("{place}: `{bad}` was accepted"));
            assert!(
                error.starts_with("Lexical error: "),
                "{place}, `{bad}`: {error}"
            );
            assert!(
                error.contains(&format!("(at line {line}, column {column})")),
                "{place}, `{bad}` at {line}:{column}: {error}"
            );
        }
        for good in [
            "\\n",
            "\\\\",
            "\\'",
            "\\\"",
            "\\0",
            "\\u{e9}",
            "\\u{10ffff}",
        ] {
            // inside `${..}` a `\"` is a quote of the expression, not an escape of the nested literal
            if *good == *"\\\"" && place.starts_with("a nested") {
                continue;
            }
            assert_eq!(
                parse_error(&format!("{before}{good}{after}")),
                None,
                "{place}: `{good}`"
            );
        }
    }
}

#[test]
fn the_message_says_what_to_write_instead() {
    for (literal, wanted) in [
        (
            r#""\x41""#,
            r"unknown escape `\x41` in a string: write `\u{41}`",
        ),
        (
            r#""\xFF""#,
            r"unknown escape `\xFF` in a string: text holds characters, not bytes; `\u{ff}` is the character U+00FF (two bytes in UTF-8), and raw bytes belong in a `Vec<u8>`",
        ),
        (
            r#""\x4""#,
            r"unknown escape `\x` in a string: a character is written by its code point, such as `\u{41}`",
        ),
        (
            r#""\u00e9""#,
            r"unknown escape `\u00e9` in a string: write `\u{e9}` for the character, or `\\u00e9` for a backslash and `u00e9`",
        ),
        (
            r#""\ud83d""#,
            r"unknown escape `\u` in a string: a character is written by its code point, such as `\u{e9}`",
        ),
        (
            r#""\u{zz}""#,
            r"`\u{zz}` is not a character: `\u{..}` takes one to six hex digits, such as `\u{e9}`",
        ),
        (
            r#""\u{41""#,
            r"`\u{41` has no closing `}`: write one to six hex digits, such as `\u{e9}`",
        ),
        (
            r#""\u{110000}""#,
            r"`\u{110000}` is not a character: code points run from 0 to 10ffff, without d800 to dfff",
        ),
        (
            r#""\d""#,
            r"unknown escape `\d` in a string: write `\\d` for a backslash and `d`, or `d` alone",
        ),
        (
            r#""\d+\.\d""#,
            r"unknown escape `\d` in a string: write `\\d` for a backslash and `d`, or `d` alone (and 2 more unknown escapes in this literal)",
        ),
        (
            r"'\$'",
            r"unknown escape `\$` in a char literal: write `$` alone",
        ),
        (
            r"'\u00e9'",
            r"unknown escape `\u00e9` in a char literal: write `\u{e9}`",
        ),
        (
            "\"a\\\nb\"",
            r"a `\` at the end of a line does not join it to the next one: delete it (a string may span lines), or join two strings with `+`",
        ),
    ] {
        assert_eq!(
            first_token(literal),
            Token::Invalid(wanted.to_string()),
            "{literal}"
        );
    }
}

#[test]
fn an_unterminated_literal_is_still_reported_as_one() {
    for (literal, wanted) in [
        ("\"a\\", "unterminated string literal"),
        ("\"a\\q", "unterminated string literal"),
        ("'\\", "unterminated char literal `'\\`"),
        ("'\\\n", "unterminated char literal `'\\`"),
    ] {
        assert_eq!(
            first_token(literal),
            Token::Invalid(wanted.to_string()),
            "{literal:?}"
        );
    }
}

#[test]
fn a_raw_string_keeps_its_backslashes() {
    assert_eq!(
        first_token("r#\"\\d+\\xFF\\u{zz}\"#"),
        Token::StringLiteral("\\d+\\xFF\\u{zz}".to_string())
    );
}

fn project(source: &str) -> (TempDir, PathBuf) {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("s.wj");
    fs::write(&file, source).unwrap();
    (dir, file)
}

fn wj(args: &[&str], file: &Path) -> Output {
    Command::new(WJ).args(args).arg(file).output().unwrap()
}

fn all_output(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

const HEX_BYTE: &str = "fn main() {\n    let s = \"\\xFF\"\n    let mut out = \"${s.len()}:\"\n    for b in s.bytes() { out = out + \" ${b}\" }\n    println(out)\n}\n";

#[test]
fn the_interpreter_refuses_a_hex_byte_escape() {
    let (_d, f) = project(HEX_BYTE);
    let o = wj(&["run", "--interpret"], &f);
    assert!(
        !o.status.success() && !all_output(&o).contains("120 70 70"),
        "{}",
        all_output(&o)
    );
    assert!(
        all_output(&o).contains("unknown escape `\\xFF`"),
        "{}",
        all_output(&o)
    );
}

#[test]
fn every_compiled_target_refuses_a_hex_byte_escape() {
    for target in ["rust", "javascript", "go"] {
        let (d, f) = project(HEX_BYTE);
        let out = d.path().join("out");
        let o = wj(
            &[
                "build",
                "--target",
                target,
                "--no-cargo",
                "--output",
                out.to_str().unwrap(),
            ],
            &f,
        );
        assert!(
            !o.status.success(),
            "{target} accepted it:\n{}",
            all_output(&o)
        );
        assert!(
            all_output(&o).contains("unknown escape `\\xFF`"),
            "{target}:\n{}",
            all_output(&o)
        );
    }
}

#[test]
fn check_reports_each_literal_with_a_bad_escape_at_its_own_place() {
    let (_d, f) = project("fn main() {\n    println(\"\\d+ é \\w\")\n    let c = '\\x41'\n    println(\"ok ${\"\\q\".len()}\")\n}\n");
    let o = wj(&["check"], &f);
    let text = all_output(&o);
    assert!(!o.status.success(), "{text}");
    for place in ["s.wj:2:14", "s.wj:3:14"] {
        assert!(text.contains(place), "{place} missing:\n{text}");
    }
    assert_eq!(
        text.matches("error[WJ0012]").count(),
        2,
        "one report for each literal:\n{text}"
    );

    let (_d, f) = project("fn main() {\n    println(\"ok ${\"\\q\".len()}\")\n}\n");
    let text = all_output(&wj(&["check"], &f));
    assert!(
        text.contains("error[WJ0012]: unknown escape `\\q`") && text.contains("s.wj:2:20"),
        "inside an interpolation:\n{text}"
    );
}

#[test]
fn the_formatter_leaves_escapes_as_written() {
    // a file that does not parse is refused, and not touched
    for (source, formats) in [(LISTED, true), (HEX_BYTE, false)] {
        let (_d, f) = project(source);
        let o = wj(&["fmt"], &f);
        assert_eq!(o.status.success(), formats, "{}", all_output(&o));
        assert_eq!(fs::read_to_string(&f).unwrap(), source);
    }
}

/// Every listed escape as an argument, a constant, a pattern, beside and inside an interpolation; `show` prints bytes.
const LISTED: &str = r#"const K: string = "k\u{7f}\0"

fn show(s: string) {
    let mut out = ""
    for b in s.bytes() { out = out + "${b} " }
    println(out)
}

fn name(s: string) -> int {
    match s {
        "a\nb" => 1,
        "q\"\\" => 2,
        "\u{1F600}" => 3,
        "\0" => 4,
        "\r" => 5,
        _ => 0,
    }
}

fn code(c: char) -> int {
    match c {
        '\n' => 1,
        '\'' => 2,
        '\\' => 3,
        '\0' => 4,
        '\u{41}' => 5,
        '\t' => 6,
        '\r' => 7,
        '\"' => 8,
        _ => 0,
    }
}

fn main() {
    let x = 7
    show("\n\t\r\\\"\'\0")
    show("\01\u{80}\u{e9}\u{ff}\u{2028}")
    show("\u{feff}\u{202e}\u{2066}")
    show("${x}\0\u{202e}\u{1}\\\"{}{x}")
    show("\$${x}$\{x}")
    show(K)
    show("a\n${"\u{e9}\0".len()}b")
    println("${name("a\nb")}${name("q\"\\")}${name("\u{1F600}")}${name("\0")}${name("\r")}")
    println("${code('\n')}${code('\'')}${code('\\')}${code('\0')}${code('A')}${code('\t')}${code('\r')}${code('"')}")
    println("${'\u{202e}' == '\u{202e}'}")
}
"#;

/// The UTF-8 bytes of each string above, by hand.
const LISTED_OUT: &str = "10 9 13 92 34 39 0 \n\
    0 49 194 128 195 169 195 191 226 128 168 \n\
    239 187 191 226 128 174 226 129 166 \n\
    55 0 226 128 174 1 92 34 123 125 123 120 125 \n\
    36 55 36 123 120 125 \n\
    107 127 0 \n\
    97 10 51 98 \n\
    12345\n\
    12345678\n\
    true\n";

#[test]
fn listed_escapes_give_the_same_bytes_interpreted() {
    let (_d, f) = project(LISTED);
    for engine in ["resolved", "walker"] {
        let o = wj(&["run", "--interpret", "--engine", engine], &f);
        assert!(o.status.success(), "{engine}:\n{}", all_output(&o));
        assert_eq!(String::from_utf8_lossy(&o.stdout), LISTED_OUT, "{engine}");
    }
}

fn build(target: &str) -> (TempDir, PathBuf) {
    let (d, f) = project(LISTED);
    let out = d.path().join("out");
    let o = wj(
        &[
            "build",
            "--target",
            target,
            "--no-cargo",
            "--output",
            out.to_str().unwrap(),
        ],
        &f,
    );
    assert!(o.status.success(), "{target}:\n{}", all_output(&o));
    (d, out)
}

fn runs_to_the_listed_output(what: &str, c: &mut Command) {
    let o = c.output().unwrap();
    assert!(o.status.success(), "{what}:\n{}", all_output(&o));
    assert_eq!(String::from_utf8_lossy(&o.stdout), LISTED_OUT, "{what}");
}

#[test]
fn listed_escapes_give_the_same_bytes_compiled_to_rust() {
    let (d, f) = project(LISTED);
    let _ = d;
    let o = wj(&["run", "--compiled"], &f);
    assert!(o.status.success(), "{}", all_output(&o));
    assert_eq!(String::from_utf8_lossy(&o.stdout), LISTED_OUT);
}

#[test]
fn listed_escapes_keep_their_spelling_in_the_rust_text() {
    let (_d, out) = build("rust");
    let mut rust = String::new();
    let mut dirs = vec![out];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                rust.push_str(&fs::read_to_string(path).unwrap());
            }
        }
    }
    for wanted in [
        r#""\n\t\r\\\"'\0""#,
        "\"\\01\u{80}éÿ\u{2028}\"",
        "\"\u{feff}\\u{202e}\\u{2066}\"",
        r#""q\"\\" =>"#,
        "'\\'' =>",
        "'\\u{202e}'",
    ] {
        assert!(
            rust.contains(wanted),
            "{wanted:?} is not in the generated Rust:\n{rust}"
        );
    }
}

#[test]
fn listed_escapes_give_the_same_bytes_in_javascript_and_go() {
    for (tool, version, target, args) in [
        ("node", "--version", "javascript", &["main.mjs"][..]),
        ("go", "version", "go", &["run", "."][..]),
    ] {
        if !Command::new(tool)
            .arg(version)
            .output()
            .is_ok_and(|o| o.status.success())
        {
            eprintln!("{tool} is not installed: {target} not run");
            continue;
        }
        let (_d, out) = build(target);
        runs_to_the_listed_output(target, Command::new(tool).args(args).current_dir(&out));
    }
}
