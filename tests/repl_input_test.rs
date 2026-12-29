//! What `wj repl` does with an input is read from the parser and the session, not from the spelling of the text: when an
//! input is complete, when it declares an item, and when a word is a command of the prompt.
//!
//! Oracle for "is it complete": cut a program that parses anywhere between two tokens. No prefix is wrong, so the REPL
//! either accepts it or waits for the rest; the parser is never asked what it thinks of its own error text.

use std::io::Write;
use std::process::{Command, Stdio};
use windjammer::interpreter::loader::parse_source;
use windjammer::interpreter::repl::needs_more;
use windjammer::lexer::{Lexer, Token};

/// Standard output and standard error of a session, and whether it ran to the end of its input.
fn repl(input: &str) -> (String, String) {
    let dir = tempfile::tempdir().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_wj"))
        .arg("repl")
        .current_dir(dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let o = child.wait_with_output().unwrap();
    assert_eq!(o.status.code(), Some(0));
    (
        String::from_utf8_lossy(&o.stdout).into(),
        String::from_utf8_lossy(&o.stderr).into(),
    )
}

#[test]
fn a_name_of_the_session_comes_before_a_command_of_that_name() {
    for word in ["exit", "quit"] {
        let (out, err) = repl(&format!("let {word} = 3\n{word}\n{word} + 1\n"));
        assert_eq!(out, "3\n4\n", "a variable `{word}`: {err}");
        assert!(
            err.contains(&format!(
                "note: `{word}` is a name of this session; `:q` leaves the REPL"
            )),
            "{err}"
        );
        let (out, err) = repl(&format!(
            "const {word}: int = 5\n{word}\n:q\nprintln(\"not reached\")\n"
        ));
        assert_eq!(out, "5\n", "a constant `{word}`: {err}");
        // without such a name the word leaves, also again after `:reset`
        assert_eq!(repl(&format!("{word}\nprintln(\"not reached\")\n")).0, "");
        assert_eq!(
            repl(&format!(
                "let {word} = 3\n:reset\n{word}\nprintln(\"not reached\")\n"
            ))
            .0,
            ""
        );
    }
}

#[test]
fn an_error_is_reported_at_once_whatever_the_names_in_it_are_called() {
    // the parser's message quotes the name it met; `eof` and `rbrace` in a name say nothing about the end of the input
    for name in ["eof", "Geofence", "rbrace", "other"] {
        let bad = [
            format!("struct {name} {name}"),
            format!("struct P {{ x: int }} {name}"),
            format!("let 5 {name} = 3"),
            format!("fn {name} {name}()"),
        ];
        for input in bad {
            assert!(
                !needs_more(&input),
                "`{input}` cannot be repaired by more text"
            );
            let (out, err) = repl(&format!("{input}\nprintln(\"next input\")\n"));
            assert_eq!(out, "next input\n", "after `{input}`: {err}");
            assert_eq!(err.matches("parse error").count(), 1, "{err}");
        }
    }
}

#[test]
fn an_input_that_stops_after_a_dot_or_a_keyword_goes_on_with_the_next_line() {
    assert_eq!(repl("let xs = [1, 2, 3]\nxs.\nlen()\n").0, "3\n");
    assert_eq!(repl("const\nLIMIT: int = 5\nLIMIT\n").0, "5\n");
    assert_eq!(
        repl("fn\ntwice(n: int) -> int { n * 2 }\ntwice(4)\n").0,
        "8\n"
    );
    // a blank line still ends an input that never completes
    let (out, err) = repl("1 +\n\nprintln(\"next input\")\n");
    assert_eq!(out, "next input\n");
    assert!(err.contains("parse error"), "{err}");
}

#[test]
fn every_form_of_item_a_file_may_hold_is_an_item_at_the_prompt() {
    let forms = [
        "pub\tfn four() -> int { 4 }",
        "durable fn four() -> int { 4 }",
        "/// Four.\nfn four() -> int { 4 }",
        "fn\tfour() -> int { 4 }",
        "@inline\nfn four() -> int { 4 }",
        "struct\tP { n: int }\nimpl\tP { fn n(self) -> int { self.n } }\nfn four() -> int { P { n: 4 }.n() }",
    ];
    for form in forms {
        let (out, err) = repl(&format!("{form}\nfour()\n"));
        assert_eq!(out, "4\n", "{form}: {err}");
    }
}

/// Byte offsets of the end of every token of `src`.
fn token_ends(src: &str) -> Vec<usize> {
    Lexer::new(src)
        .tokenize_with_locations()
        .iter()
        .filter(|t| t.token != Token::Eof)
        .map(|t| t.byte_end)
        .collect()
}

fn parses(src: &str) -> bool {
    parse_source(src, "<repl>").is_ok()
        || parse_source(&format!("fn f() {{\n{src}\n}}"), "<repl>").is_ok()
}

/// Items and statements, one of each form.
const INPUTS: &[&str] = &[
    "let total = 1 + 2 * (3 - 4)",
    "let mut names: Vec<string> = vec![\"a\", \"b\"]",
    "let (a, b) = (1, 2)",
    "xs.map(|x| x + 1).filter(|x| x > 2)",
    "if a > 1 { 5 } else if b { 6 } else { 7 }",
    "match shape { Shape::Dot => 1, Shape::Box(w, h) if w > h => w, _ => 0 }",
    "for i in 0..10 { println(\"${i}\") }",
    "while n < 3 { n += 1 }",
    "'outer: loop { break 'outer }",
    "let f = |x: int| x + five",
    "return a && !b",
    "a |> f |> g(2)",
    "x as u8",
    "fn add(a: int, b: int) -> int { a + b }",
    "pub fn first<T: Clone>(xs: Vec<T>) -> Option<T> where T: Debug { xs.first() }",
    "async fn load() -> int { 4 }",
    "@test\nfn works() { assert(true) }",
    "struct Point { x: int, y: int }",
    "@derive(Clone, Debug)\nstruct Pair(int, string)",
    "enum Shape { Dot, Box(int, int), Named { name: string } }",
    "trait Area { fn area(self) -> int }",
    "impl Area for Shape { fn area(self) -> int { 1 } }",
    "use std::math::sqrt as root",
    "const LIMIT: int = 5",
    "static NAME: string = \"n\"",
    "type Id = int",
];

#[test]
fn no_prefix_of_a_program_is_reported_as_wrong() {
    let (mut cuts, mut refused) = (0, Vec::new());
    for src in INPUTS {
        assert!(parses(src), "`{src}` is meant to parse");
        assert!(!needs_more(src), "`{src}` is complete");
        for end in token_ends(src) {
            let prefix = &src[..end];
            cuts += 1;
            if !needs_more(prefix) && !parses(prefix) {
                refused.push(prefix);
            }
        }
    }
    // a word that could still become a label or a keyword is judged as it stands: its reader looks one token ahead
    assert_eq!(refused, ["'outer"]);
    assert!(cuts > 300, "only {cuts} cuts");
}

/// The other direction: a token that starts nothing, put between two tokens of a program, is an error that no further
/// text repairs, so the REPL reports it and never waits.
#[test]
fn an_error_before_the_last_token_is_never_waited_for() {
    let mut wrong = 0;
    for src in INPUTS {
        let ends = token_ends(src);
        // put a token that starts nothing after each cut of the program that still wants more
        for end in &ends[..ends.len() - 1] {
            let input = format!("{} =>=> {}", &src[..*end], &src[*end..]);
            if windjammer::interpreter::source_scan::scan(&input).open() || parses(&input) {
                continue;
            }
            wrong += 1;
            assert!(!needs_more(&input), "`{input}` has an error before its end");
        }
    }
    assert!(wrong > 200, "only {wrong} wrong inputs");
}

/// An own `enum Ordering` entered at the prompt is no std `Ordering`: it has no `max`.
#[test]
fn an_own_ordering_entered_at_the_prompt_has_no_max() {
    let (out, err) = repl(
        "@derive(Debug, Clone, PartialEq)\nenum Ordering { Low, High }\nOrdering::High.max(Ordering::Low)\n",
    );
    assert_eq!(out, "", "{err}");
    assert!(err.contains("no method `max`"), "{err}");
}

/// A `trait Ord` of one input decides the `impl Ord for S` of a later one: `Option<S>` is then no std `Ord` value.
#[test]
fn an_own_ord_of_an_earlier_input_decides_a_later_impl() {
    let (out, err) = repl(
        "trait Ord { fn cmp(self, other: int) -> string }\n\
         @derive(Debug, Clone)\nstruct S { a: int }\n\
         impl Ord for S { fn cmp(self, other: int) -> string { \"own\" } }\n\
         Some(S { a: 1 }).max(Some(S { a: 2 }))\n",
    );
    assert_eq!(out, "", "{err}");
    assert!(err.contains("`Option<S>` has no method `max`"), "{err}");
}
