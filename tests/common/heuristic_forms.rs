//! The forms of a name guess that the first three heuristic counts do not see.
//!
//! `tests/common/heuristic_scan.rs` counts a name literal that is compared, searched or matched on its own. The same
//! guess can be written in other ways, and each of them is counted here once, in a section of its own:
//!
//! * `matches_list_names`: a name in the patterns of `matches!(x, "a" | "b")`, at any depth (`Some("a" | "b")`).
//! * `pattern_names`: a name inside a larger pattern: a tuple, list, field or `if let` pattern (`("insert", 0) =>`,
//!   `Call { name: "x", .. } =>`, `if let (Some("From"), _) = ..`).
//! * `name_lists`: a list of names that code searches: a constant table, a local list, an inline list that is searched
//!   (`["a", "b"].contains(&n)`) or walked by a loop that compares its item, and a table filled by `t.insert("a", ..)`.
//!   One row per table, so a list can only get shorter.
//! * `other_comparisons`: a name compared through a wrapper (`== Some("x")`, `== "x".to_string()`), searched by another
//!   text method (`trim_end_matches("x")`, `find("x")`, `eq_ignore_ascii_case("x")`, `contains_key("x")`), compared
//!   through a constant (`n == TASK_TYPE`), or handed to a function that compares its text argument (`is_call(e, "x")`).
//! * `name_test_calls`: a call to one of the shared name tests ([`NAME_TESTS`]), which answer from a spelling.
//! * `rust_text_searches`: a search of generated Rust text for a piece of Rust that is no name (`ends_with(".take()")`,
//!   `starts_with('&')`). Names in that text (`contains("String::from(")`, `ends_with("_usize")`) are name matches.
//!
//! Not counted, because nothing is decided by them: text that is written out, separators that cut a path or a type
//! apart (`rsplit("::")`, `split('<')`), keys read from a parsed document (`doc.get("policy")`), tables of diagnostic
//! codes, and the rows that register the interpreter's functions (`r.func("fs::read", ..)`).
#![allow(dead_code)]

use super::heuristic_scan::{spells_name, string_literals, Exempt, Lit};
use std::collections::{BTreeMap, BTreeSet};

/// The shared tests that answer "is this std's map / set / vector?" from the spelling of a type name.
pub const NAME_TESTS: &[&str] = &[
    "is_map_type_name",
    "is_set_type_name",
    "is_map_or_set_type_name",
    "builtin_container",
    "builtin_container_of_custom_text",
];

/// Text methods that look for their argument, besides the five that `name_matches` counts.
const OTHER_SEARCHES: &[&str] = &[
    "eq",
    "ne",
    "eq_ignore_ascii_case",
    "contains_key",
    "trim_matches",
    "trim_start_matches",
    "trim_end_matches",
    "find",
    "rfind",
    "split",
    "rsplit",
    "splitn",
    "split_once",
    "rsplit_once",
    "replace",
    "replacen",
    "matches",
    "match_indices",
];

const NAME_SEARCHES: &[&str] = &[
    "starts_with",
    "ends_with",
    "contains",
    "strip_prefix",
    "strip_suffix",
];

/// Calls between a literal and its comparison that keep the text: `== "x".to_string()`.
const TEXT_CONVERSIONS: &[&str] = &[
    ".to_string()",
    ".to_owned()",
    ".into()",
    ".as_str()",
    ".as_ref()",
];

/// Constructors that only wrap a compared text: `== Some("x")`, `== String::from("x")`.
const WRAPPERS: &[&str] = &[
    "Some",
    "Ok",
    "Err",
    "String::from",
    "Cow::Borrowed",
    "Cow::from",
];

/// What the scan of one file has to know about the others.
#[derive(Debug, Default, Clone)]
pub struct SharedNames {
    /// Text constants whose value is a counted name: `const TASK_TYPE: &str = "Task"`.
    pub name_constants: BTreeSet<String>,
    /// Functions that return `bool` and compare a text parameter, `fn is_call(e: &Expr, name: &str)`, with the positions
    /// of those parameters (`self` not counted).
    pub comparing_fns: BTreeMap<String, BTreeSet<usize>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Form {
    MatchesListName,
    PatternName,
    NameList,
    OtherComparison,
    NameTestCall,
    RustTextSearch,
}

/// One occurrence: form, char index, the literal or identifier, and the table it is an entry of (name lists only).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormHit {
    pub form: Form,
    pub at: usize,
    pub text: String,
    pub table: String,
}

// ---------------------------------------------------------------------------------------------
// Brackets, words and neighbors in stripped code
// ---------------------------------------------------------------------------------------------

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The brackets of a stripped file: for each position the innermost open bracket around it, for each open one its close.
struct Brackets {
    enclosing: Vec<Option<usize>>,
    close_of: BTreeMap<usize, usize>,
}

fn brackets(code: &[char]) -> Brackets {
    let mut stack: Vec<usize> = Vec::new();
    let mut enclosing = Vec::with_capacity(code.len());
    let mut close_of = BTreeMap::new();
    for (k, &c) in code.iter().enumerate() {
        if matches!(c, ')' | ']' | '}') {
            if let Some(open) = stack.pop() {
                close_of.insert(open, k);
            }
        }
        enclosing.push(stack.last().copied());
        if matches!(c, '(' | '[' | '{') {
            stack.push(k);
        }
    }
    Brackets {
        enclosing,
        close_of,
    }
}

fn at(code: &[char], i: usize) -> char {
    code.get(i).copied().unwrap_or('\0')
}

/// First position from `j` on that is not blank.
fn skip_blank(code: &[char], mut j: usize) -> usize {
    while j < code.len() && code[j].is_whitespace() {
        j += 1;
    }
    j
}

/// Position after the last non-blank char before `j`.
fn back_blank(code: &[char], mut j: usize) -> usize {
    while j > 0 && code[j - 1].is_whitespace() {
        j -= 1;
    }
    j
}

/// The word that starts at `j` (empty when none does).
fn word_at(code: &[char], j: usize) -> String {
    code[j.min(code.len())..]
        .iter()
        .take_while(|c| is_word(**c))
        .collect()
}

/// Start of the path (`a::b::c`) that ends just before `end`.
fn path_start(code: &[char], end: usize) -> usize {
    let mut j = end;
    while j > 0 && (is_word(code[j - 1]) || code[j - 1] == ':') {
        j -= 1;
    }
    j
}

fn text_of(code: &[char], a: usize, b: usize) -> String {
    code[a.min(b)..b.min(code.len())].iter().collect()
}

fn starts_at(code: &[char], j: usize, what: &str) -> bool {
    what.chars().enumerate().all(|(k, c)| at(code, j + k) == c)
}

// ---------------------------------------------------------------------------------------------
// Patterns
// ---------------------------------------------------------------------------------------------

/// Past the alternatives that follow a pattern (`| "b" | Some(_)`), to the first char that is not part of them.
fn after_alternatives(code: &[char], b: &Brackets, end: usize) -> usize {
    let mut j = skip_blank(code, end);
    while at(code, j) == '|' && at(code, j + 1) != '|' {
        j = skip_blank(code, j + 1);
        loop {
            let c = at(code, j);
            if is_word(c) {
                let w = word_at(code, j);
                if w == "if" {
                    break;
                }
                j += w.chars().count();
            } else if matches!(c, '(' | '[' | '{') {
                match b.close_of.get(&j) {
                    Some(&close) => j = close + 1,
                    None => return j,
                }
            } else if matches!(c, ':' | '&') {
                j += 1;
            } else {
                break;
            }
            j = skip_blank(code, j);
        }
    }
    j
}

/// The pattern of `let` that contains position `p` at its top level: `let` comes before it in the same statement.
fn in_let_pattern(code: &[char], p: usize) -> bool {
    let mut j = p;
    while j > 0 && !matches!(code[j - 1], ';' | '{' | '}' | '=' | ')' | ']') {
        j -= 1;
    }
    let mut k = j;
    while k < p {
        let w = word_at(code, k);
        if w == "let" {
            return true;
        }
        k += w.chars().count().max(1);
    }
    false
}

/// `Name {` opens a pattern with fields; `else {`, `) {` and `match x {` open a block.
fn is_field_pattern(code: &[char], open: usize) -> bool {
    let end = back_blank(code, open);
    let path = text_of(code, path_start(code, end), end);
    path.rsplit("::")
        .next()
        .is_some_and(|last| last.starts_with(|c: char| c.is_uppercase()))
}

/// Where in `matches!(x, PATTERNS if GUARD)` the patterns are, for the macro's `(` at `open`.
fn matches_patterns(
    code: &[char],
    b: &Brackets,
    open: usize,
    close: usize,
) -> Option<(usize, usize)> {
    let mut from = None;
    let mut k = open + 1;
    while k < close {
        if let Some(&c) = b.close_of.get(&k) {
            k = c + 1;
            continue;
        }
        match from {
            None if code[k] == ',' => from = Some(k + 1),
            Some(f) if word_at(code, k) == "if" && !is_word(code[k - 1]) => return Some((f, k)),
            _ => {}
        }
        k += 1;
    }
    from.map(|f| (f, close))
}

/// The form of a literal that stands in a pattern, or `None`.
fn pattern_form(code: &[char], b: &Brackets, lit: &Lit) -> Option<Form> {
    let (mut from, mut to) = (lit.start, lit.end);
    loop {
        let next = after_alternatives(code, b, to);
        let guard = word_at(code, next) == "if";
        let open = b.enclosing.get(from).copied().flatten();
        if let Some(open) = open.filter(|o| is_macro(code, *o, "matches")) {
            let (a, z) = matches_patterns(code, b, open, *b.close_of.get(&open)?)?;
            return (from >= a && from < z).then_some(Form::MatchesListName);
        }
        if starts_at(code, next, "=>")
            || (guard && (at(code, from) != '{' || is_field_pattern(code, from)))
        {
            return Some(Form::PatternName);
        }
        if at(code, next) == '=' && at(code, next + 1) != '=' && in_let_pattern(code, from) {
            return Some(Form::PatternName);
        }
        let open = open?;
        if !matches!(at(code, next), ')' | ']' | '}' | ',')
            || at(code, back_blank(code, open).wrapping_sub(1)) == '!'
        {
            return None; // no pattern, or an argument of another macro
        }
        (from, to) = (open, *b.close_of.get(&open)? + 1);
    }
}

/// The bracket at `open` belongs to `name!`.
fn is_macro(code: &[char], open: usize, name: &str) -> bool {
    let end = back_blank(code, open);
    end > 0 && code[end - 1] == '!' && text_of(code, path_start(code, end - 1), end - 1) == name
}

// ---------------------------------------------------------------------------------------------
// Comparisons
// ---------------------------------------------------------------------------------------------

/// `==` or `!=` right before `start` (behind `&` and `*`) or at `end`.
fn compared(code: &[char], start: usize, end: usize) -> bool {
    let mut s = back_blank(code, start);
    while s > 0 && matches!(code[s - 1], '&' | '*') {
        s = back_blank(code, s - 1);
    }
    let e = skip_blank(code, end);
    let eq = |j: usize| (at(code, j) == '=' || at(code, j) == '!') && at(code, j + 1) == '=';
    (s >= 2 && eq(s - 2)) || eq(e)
}

/// The method whose first argument starts at `start`: `x.find(` or `x.find(&`.
fn method_of_argument(code: &[char], start: usize) -> String {
    let mut s = back_blank(code, start);
    while s > 0 && matches!(code[s - 1], '&' | '*' | '[') {
        s = back_blank(code, s - 1);
    }
    if s == 0 || code[s - 1] != '(' {
        return String::new();
    }
    let end = back_blank(code, s - 1);
    let mut j = end;
    while j > 0 && is_word(code[j - 1]) {
        j -= 1;
    }
    if at(code, back_blank(code, j).wrapping_sub(1)) == '.' {
        text_of(code, j, end)
    } else {
        String::new()
    }
}

/// Past the conversions that keep a text (`.to_string()`).
fn after_conversions(code: &[char], end: usize) -> usize {
    let mut e = end;
    while let Some(c) = TEXT_CONVERSIONS
        .iter()
        .find(|c| starts_at(code, skip_blank(code, e), c))
    {
        e = skip_blank(code, e) + c.len();
    }
    e
}

/// The value at `from..to` is compared through wrappers: `== Some("x")`, `== ("a", "b")`, `== "x".to_string()`.
fn wrapped_comparison(code: &[char], b: &Brackets, from: usize, to: usize) -> bool {
    let (mut from, mut to) = (from, to);
    loop {
        to = after_conversions(code, to);
        if compared(code, from, to) {
            return true;
        }
        let Some(open) = b.enclosing.get(from).copied().flatten() else {
            return false;
        };
        let Some(&close) = b.close_of.get(&open) else {
            return false;
        };
        // the value is a whole element of the group
        let e = skip_blank(code, to);
        if code[open] == '{' || !(e == close || at(code, e) == ',') {
            return false;
        }
        let end = back_blank(code, open);
        let start = path_start(code, end);
        let path = text_of(code, start, end);
        if !(path.is_empty() && at(code, end.wrapping_sub(1)) != '!'
            || WRAPPERS.contains(&path.as_str()))
        {
            return false;
        }
        (from, to) = (start.min(open), close + 1);
    }
}

/// The function that gets the literal as a whole argument, and the argument's position: `is_call(e, "x")` is
/// `("is_call", 1)`, and so is `is_call(e, Some("x"))`.
fn function_of_argument(code: &[char], b: &Brackets, lit: &Lit) -> Option<(String, usize)> {
    let (mut from, mut to) = (lit.start, lit.end);
    loop {
        let open = b.enclosing.get(from).copied().flatten()?;
        let close = *b.close_of.get(&open)?;
        let e = skip_blank(code, after_conversions(code, to));
        if code[open] != '(' || !(e == close || at(code, e) == ',') {
            return None;
        }
        let end = back_blank(code, open);
        let start = path_start(code, end);
        let path = text_of(code, start, end);
        if !WRAPPERS.contains(&path.as_str()) {
            let commas = top_level_commas(code, b, open + 1, from);
            return Some((path.rsplit("::").next().unwrap_or("").to_string(), commas));
        }
        (from, to) = (start, close + 1);
    }
}

/// The commas between `from` and `to` that no inner bracket holds.
fn top_level_commas(code: &[char], b: &Brackets, from: usize, to: usize) -> usize {
    let mut n = 0;
    let mut k = from;
    while k < to {
        if let Some(&c) = b.close_of.get(&k) {
            k = c + 1;
            continue;
        }
        n += usize::from(code[k] == ',');
        k += 1;
    }
    n
}

// ---------------------------------------------------------------------------------------------
// Lists
// ---------------------------------------------------------------------------------------------

/// A constant with an initializer: its name, whether its type is one plain text, and the initializer's span.
struct Constant {
    name: String,
    one_text: bool,
    from: usize,
    to: usize,
}

fn constants(code: &[char], b: &Brackets) -> Vec<Constant> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < code.len() {
        if !is_word(code[i]) {
            i += 1;
            continue;
        }
        let w = word_at(code, i);
        let lifetime = i > 0 && code[i - 1] == '\'';
        i += w.chars().count();
        if lifetime || (w != "const" && w != "static") {
            continue;
        }
        let mut j = skip_blank(code, i);
        if word_at(code, j) == "mut" {
            j = skip_blank(code, j + 3);
        }
        let name = word_at(code, j);
        let colon = skip_blank(code, j + name.chars().count());
        if name.is_empty() || at(code, colon) != ':' {
            continue;
        }
        // the type, up to `=` or `;`, then the initializer, up to `;`; brackets are skipped whole
        let mut eq = 0;
        let mut k = colon + 1;
        while k < code.len() {
            if let Some(&c) = b.close_of.get(&k) {
                k = c + 1;
                continue;
            }
            if code[k] == '=' && eq == 0 {
                eq = k;
            }
            if code[k] == ';' || matches!(code[k], ')' | ']' | '}') {
                break;
            }
            k += 1;
        }
        if eq > 0 {
            let ty: String = code[colon + 1..eq]
                .iter()
                .filter(|c| !c.is_whitespace())
                .collect();
            let one_text = matches!(ty.as_str(), "&str" | "&'staticstr");
            out.push(Constant {
                name,
                one_text,
                from: eq + 1,
                to: k,
            });
        }
    }
    out
}

/// The words of `const NAMES: &str = "push pop insert"` when the file splits it: a list of names in one text.
fn words_of_list<'a>(code: &[char], name: &str, text: &'a str) -> Vec<&'a str> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut k = 0;
    let mut split = false;
    while k < code.len() {
        let w = word_at(code, k);
        let n = w.chars().count();
        split = split || (w == name && starts_at(code, skip_blank(code, k + n), ".split"));
        k += n.max(1);
    }
    if split && words.len() > 2 && words.iter().all(|w| w.chars().all(is_word)) {
        words
    } else {
        Vec::new()
    }
}

/// The words of a loop's pattern: `(i, name)` in `for (i, name) in [..]`.
fn loop_words(code: &[char], in_word: usize) -> Vec<String> {
    let mut j = in_word;
    while j > 0
        && !(word_at(code, j) == "for" && !is_word(code[j - 1]))
        && !matches!(code[j], ';' | '{' | '}')
    {
        j -= 1;
    }
    let mut out = Vec::new();
    let mut k = j + word_at(code, j).chars().count();
    while k < in_word {
        let w = word_at(code, k);
        k += w.chars().count().max(1);
        if !w.is_empty() {
            out.push(w);
        }
    }
    out
}

/// Some use of `word` between `from` and `to` is compared or searched for.
fn word_is_compared(code: &[char], b: &Brackets, word: &str, from: usize, to: usize) -> bool {
    let mut k = from;
    while k < to {
        let w = word_at(code, k);
        let n = w.chars().count();
        if w == word && word_comparison(code, b, k, k + n) {
            return true;
        }
        k += n.max(1);
    }
    false
}

/// The word or path at `start..end` is compared, or is the argument of a text search.
fn word_comparison(code: &[char], b: &Brackets, start: usize, end: usize) -> bool {
    let start = path_start(code, start);
    let method = method_of_argument(code, start);
    wrapped_comparison(code, b, start, end)
        || (matches!(at(code, skip_blank(code, end)), ')' | ',' | ']')
            && (NAME_SEARCHES.contains(&method.as_str())
                || OTHER_SEARCHES.contains(&method.as_str())))
}

/// A `[` right after `end` indexes a value or opens an attribute; after a keyword it opens an array.
fn is_indexed(code: &[char], end: usize) -> bool {
    let mut j = end;
    while j > 0 && is_word(code[j - 1]) {
        j -= 1;
    }
    let word = text_of(code, j, end);
    (!word.is_empty() && !matches!(word.as_str(), "in" | "return" | "match" | "if" | "else"))
        || (word.is_empty() && matches!(at(code, end.wrapping_sub(1)), ')' | ']' | '#' | '?'))
}

/// The table a literal in an array belongs to: the name it is bound to, or `[inline]` for a list that is searched where
/// it is written. `None` when the array is not searched (text to write out, a pattern, an argument).
fn list_of(code: &[char], b: &Brackets, lit: &Lit) -> Option<(String, usize)> {
    // the outermost array around the literal, through tuples and nested arrays
    let mut open = b.enclosing.get(lit.start).copied().flatten()?;
    let mut array = None;
    loop {
        let end = back_blank(code, open);
        let before = at(code, end.wrapping_sub(1));
        match code[open] {
            '[' if is_indexed(code, end) => break, // an index or an attribute
            '[' if before == '!' && !is_macro(code, open, "vec") => break,
            '[' => array = Some(open),
            '(' if is_word(before) || before == '!' || before == '>' => break, // a call
            '{' => break,
            _ => {}
        }
        match b.enclosing.get(open).copied().flatten() {
            Some(o) => open = o,
            None => break,
        }
    }
    let open = array?;
    let close = *b.close_of.get(&open)?;
    let mut s = back_blank(code, open);
    let is_vec = is_macro(code, open, "vec");
    if is_vec {
        s = back_blank(code, path_start(code, s - 1));
    }
    while s > 0 && matches!(code[s - 1], '&' | '*') {
        s = back_blank(code, s - 1);
    }
    let after = skip_blank(code, close + 1);
    if s >= 2 && word_at(code, s - 2) == "in" && !is_word(at(code, s.wrapping_sub(3))) {
        // `for x in [..] { body }`, perhaps with `.iter()` before the body
        let mut body = after;
        while body < code.len() && code[body] != '{' {
            body = b.close_of.get(&body).map_or(body + 1, |c| c + 1);
        }
        let end = b.close_of.get(&body).copied().unwrap_or(code.len());
        return loop_words(code, s - 2)
            .iter()
            .any(|w| word_is_compared(code, b, w, body, end))
            .then(|| ("[inline]".to_string(), open));
    }
    if [".contains(", ".iter()", ".into_iter()", ".binary_search("]
        .iter()
        .any(|m| starts_at(code, after, m))
    {
        return Some(("[inline]".to_string(), open));
    }
    if !is_vec && s > 0 && code[s - 1] == '=' && at(code, after) == ';' {
        let name = bound_name(code, s - 1)?;
        return Some((name, open));
    }
    None
}

/// The name that `let NAME = ` or `let NAME: T = ` binds, for the `=` at `eq`.
fn bound_name(code: &[char], eq: usize) -> Option<String> {
    let mut j = eq;
    while j > 0
        && !matches!(code[j - 1], '{' | '}')
        && !(word_at(code, j) == "let" && !is_word(code[j - 1]))
    {
        j -= 1;
    }
    if word_at(code, j) != "let" {
        return None;
    }
    let mut k = skip_blank(code, j + 3);
    if word_at(code, k) == "mut" {
        k = skip_blank(code, k + 3);
    }
    let name = word_at(code, k);
    (!name.is_empty()).then_some(name)
}

/// `table.insert("name", ..)`: the table's name.
fn insert_table(code: &[char], lit: &Lit) -> Option<String> {
    if method_of_argument(code, lit.start) != "insert" {
        return None;
    }
    let paren = back_blank(code, lit.start) - 1;
    let dot = back_blank(code, back_blank(code, paren) - "insert".len()) - 1;
    let end = back_blank(code, dot);
    let mut j = end;
    while j > 0 && is_word(code[j - 1]) {
        j -= 1;
    }
    Some(if j < end {
        text_of(code, j, end)
    } else {
        "[inline]".to_string()
    })
}

// ---------------------------------------------------------------------------------------------
// Generated Rust text
// ---------------------------------------------------------------------------------------------

const RUST_KEYWORDS_IN_TEXT: &[&str] = &[
    "as", "async", "const", "dyn", "else", "enum", "fn", "for", "if", "impl", "in", "let", "loop",
    "match", "mod", "move", "mut", "pub", "ref", "return", "static", "struct", "trait", "type",
    "unsafe", "use", "where", "while",
];

/// A piece of Rust, not a separator: it holds an operator, a bracket of a call or a quote, or a keyword next to a blank.
pub fn is_rust_text(text: &str) -> bool {
    if text.starts_with("//") {
        return false; // a comment line of the source
    }
    if text
        .chars()
        .any(|c| matches!(c, '&' | '*' | '(' | ')' | '!' | ';' | '|' | '"' | '=' | '#'))
    {
        return true;
    }
    text.contains(' ')
        && text
            .split_whitespace()
            .any(|w| RUST_KEYWORDS_IN_TEXT.contains(&w))
}

/// Char literals outside comments and strings, as literals of one char.
fn char_literals(raw: &[char], lits: &[Lit], code: &[char]) -> Vec<Lit> {
    let mut out = Vec::new();
    let mut next = 0;
    let mut i = 0;
    while i < raw.len() {
        while next < lits.len() && lits[next].end <= i {
            next += 1;
        }
        if next < lits.len() && i >= lits[next].start {
            i = lits[next].end;
            continue;
        }
        if raw[i] == '/' && at(raw, i + 1) == '/' && at(code, i) == ' ' {
            while i < raw.len() && raw[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if raw[i] == '/' && at(raw, i + 1) == '*' && at(code, i) == ' ' {
            let mut depth = 0;
            while i < raw.len() {
                if raw[i] == '/' && at(raw, i + 1) == '*' {
                    depth += 1;
                    i += 2;
                } else if raw[i] == '*' && at(raw, i + 1) == '/' {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            continue;
        }
        if raw[i] == '\'' && at(code, i) == ' ' {
            let end = if at(raw, i + 1) == '\\' {
                let mut j = i + 3;
                while j < raw.len() && raw[j] != '\'' {
                    j += 1;
                }
                j + 1
            } else {
                i + 3
            };
            let text: String = raw[i + 1..(end - 1).min(raw.len())]
                .iter()
                .filter(|c| **c != '\\')
                .collect();
            out.push(Lit {
                start: i,
                end,
                text,
            });
            i = end;
            continue;
        }
        i += 1;
    }
    out
}

/// The literal is searched for or compared.
fn is_searched(code: &[char], lit: &Lit) -> bool {
    let m = method_of_argument(code, lit.start);
    compared(code, lit.start, lit.end)
        || NAME_SEARCHES.contains(&m.as_str())
        || OTHER_SEARCHES.contains(&m.as_str())
}

// ---------------------------------------------------------------------------------------------
// Names shared between files
// ---------------------------------------------------------------------------------------------

/// The name constants and the comparing functions one file declares (test code left out by `in_test`).
pub fn shared_names(
    raw: &str,
    code: &str,
    exempt: &Exempt,
    in_test: &dyn Fn(usize) -> bool,
) -> SharedNames {
    let raw: Vec<char> = raw.chars().collect();
    let code: Vec<char> = code.chars().collect();
    let b = brackets(&code);
    let lits = string_literals(&raw);
    let mut out = SharedNames::default();
    let own: Vec<Constant> = constants(&code, &b)
        .into_iter()
        .filter(|c| !in_test(c.from))
        .collect();
    out.name_constants = name_constants(&own, &lits, exempt);
    let mut i = 0;
    while i < code.len() {
        let w = word_at(&code, i);
        let start = i;
        i += w.chars().count().max(1);
        if w != "fn" || in_test(start) {
            continue;
        }
        let j = skip_blank(&code, i);
        let name = word_at(&code, j);
        let compared =
            compared_text_parameters(&code, &b, j + name.chars().count()).unwrap_or_default();
        if !compared.is_empty() {
            out.comparing_fns.entry(name).or_default().extend(compared);
        }
    }
    out
}

/// The constants of one plain text that spells a counted name.
fn name_constants(consts: &[Constant], lits: &[Lit], exempt: &Exempt) -> BTreeSet<String> {
    let names = |c: &Constant| {
        lits.iter().any(|l| {
            l.start >= c.from && l.end <= c.to && spells_name(&l.text) && !exempt.covers(&l.text)
        })
    };
    consts
        .iter()
        .filter(|c| c.one_text && names(c))
        .map(|c| c.name.clone())
        .collect()
}

/// For the signature after `fn name`: the positions of the text parameters that the body compares, when it returns `bool`.
fn compared_text_parameters(
    code: &[char],
    b: &Brackets,
    after_name: usize,
) -> Option<BTreeSet<usize>> {
    let mut open = after_name;
    while open < code.len() && code[open] != '(' {
        if matches!(code[open], '{' | ';') {
            return None;
        }
        open += 1;
    }
    let close = *b.close_of.get(&open)?;
    let mut body = close + 1;
    while body < code.len() && !matches!(code[body], '{' | ';') {
        body += 1;
    }
    let returns: String = code[close + 1..body.min(code.len())]
        .iter()
        .filter(|c| !c.is_whitespace())
        .collect();
    if at(code, body) != '{' || !(returns == "->bool" || returns.starts_with("->boolwhere")) {
        return None;
    }
    let end = *b.close_of.get(&body)?;
    let mut out = BTreeSet::new();
    let mut position = 0;
    let mut from = open + 1;
    while from < close {
        let mut to = from;
        while to < close && code[to] != ',' {
            to = b.close_of.get(&to).map_or(to + 1, |c| c + 1);
        }
        let parameter = text_of(code, from, to.min(close));
        from = to + 1;
        let Some((name, ty)) = parameter.split_once(':') else {
            continue;
        }; // `self`, or a trailing comma
        let ty: String = ty.chars().filter(|c| !c.is_whitespace()).collect();
        let name = name.trim().trim_start_matches("mut ");
        if (ty == "&str" || ty == "Option<&str>" || ty.starts_with("&'") && ty.ends_with("str"))
            && word_is_compared(code, b, name, body, end)
        {
            out.insert(position);
        }
        position += 1;
    }
    Some(out)
}

// ---------------------------------------------------------------------------------------------
// Files that are test code
// ---------------------------------------------------------------------------------------------

/// What `#[cfg(test)] mod name;` in one file compiles only for tests: the paths of files, and of directories (ending in
/// `/`). A file is left out of the counts because it is declared like this, never because of its own name.
pub fn test_only_paths(rel: &str, raw: &str, code: &str) -> Vec<String> {
    let raw: Vec<char> = raw.chars().collect();
    let code: Vec<char> = code.chars().collect();
    let (dir, file) = rel.rsplit_once('/').unwrap_or(("", rel));
    let own_dir = if matches!(file, "mod.rs" | "lib.rs" | "main.rs") {
        dir.to_string()
    } else {
        format!("{dir}/{}", file.trim_end_matches(".rs"))
    };
    let mut out = Vec::new();
    let mut i = 0;
    while i < code.len() {
        let w = word_at(&code, i);
        let start = i;
        i += w.chars().count().max(1);
        let j = skip_blank(&code, i);
        let name = word_at(&code, j);
        if w != "mod"
            || name.is_empty()
            || at(&code, skip_blank(&code, j + name.chars().count())) != ';'
        {
            continue;
        }
        let mut test_only = false;
        let mut path = None;
        for (a, z) in attributes_before(&code, start) {
            let words: String = code[a..z].iter().filter(|c| !c.is_whitespace()).collect();
            test_only = test_only || words == "cfg(test)" || words.starts_with("cfg(all(test,");
            if words.starts_with("path=") {
                path = raw[a..z]
                    .iter()
                    .collect::<String>()
                    .split('"')
                    .nth(1)
                    .map(str::to_string);
            }
        }
        if test_only {
            match path {
                Some(p) => out.push(format!("{dir}/{p}")),
                None => out.extend([format!("{own_dir}/{name}.rs"), format!("{own_dir}/{name}/")]),
            }
        }
    }
    out
}

/// The insides of the attributes `#[..]` right before the item whose keyword (behind `pub`) starts at `item`.
fn attributes_before(code: &[char], item: usize) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut end = back_blank(code, item);
    if at(code, end.wrapping_sub(1)) == ')' {
        while end > 0 && code[end - 1] != '(' {
            end -= 1; // `pub(crate)`
        }
        end = back_blank(code, end - 1);
    }
    if end >= 3 && word_at(code, end - 3) == "pub" {
        end = back_blank(code, end - 3);
    }
    while end > 0 && code[end - 1] == ']' {
        let mut depth = 0;
        let mut j = end;
        while j > 0 {
            j -= 1;
            match code[j] {
                ']' => depth += 1,
                '[' => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                break;
            }
        }
        if at(code, j.wrapping_sub(1)) != '#' {
            break;
        }
        out.push((j + 1, end - 1));
        end = back_blank(code, j - 1);
    }
    out
}

/// `rel` is one of the test-only paths, or lies under one.
pub fn is_test_only(rel: &str, test_only: &[String]) -> bool {
    test_only.iter().any(|p| {
        if p.ends_with('/') {
            rel.starts_with(p.as_str())
        } else {
            rel == p
        }
    })
}

// ---------------------------------------------------------------------------------------------
// The scan
// ---------------------------------------------------------------------------------------------

/// Every occurrence of the forms in one file. `counted` says that the first three counts already hold a literal, so it is
/// never counted twice; `rust_text` turns the search of generated Rust text on.
pub fn form_hits(
    raw: &str,
    code: &str,
    exempt: &Exempt,
    shared: &SharedNames,
    in_test: &dyn Fn(usize) -> bool,
    counted: &dyn Fn(usize) -> bool,
    rust_text: bool,
) -> Vec<FormHit> {
    let raw: Vec<char> = raw.chars().collect();
    let code: Vec<char> = code.chars().collect();
    let b = brackets(&code);
    let lits = string_literals(&raw);
    let consts = constants(&code, &b);
    let mut out: Vec<FormHit> = Vec::new();
    let mut local_lists: BTreeMap<usize, Vec<FormHit>> = BTreeMap::new();
    for (idx, lit) in lits.iter().enumerate() {
        if in_test(lit.start) {
            continue;
        }
        let hit = |form: Form, table: String| FormHit {
            form,
            at: lit.start,
            text: lit.text.clone(),
            table,
        };
        if !spells_name(&lit.text) || exempt.covers(&lit.text) {
            if rust_text
                && !spells_name(&lit.text)
                && is_rust_text(&lit.text)
                && is_searched(&code, lit)
            {
                out.push(hit(Form::RustTextSearch, String::new()));
            }
            if let Some(c) = consts
                .iter()
                .find(|c| c.one_text && lit.start >= c.from && lit.end <= c.to)
            {
                let words = words_of_list(&code, &c.name, &lit.text);
                out.extend(words.iter().filter(|w| !exempt.covers(w)).map(|w| FormHit {
                    text: w.to_string(),
                    ..hit(Form::NameList, c.name.clone())
                }));
            }
            continue;
        }
        if counted(idx) {
            continue;
        }
        if let Some(form) = pattern_form(&code, &b, lit) {
            out.push(hit(form, String::new()));
        } else if let Some(c) = consts
            .iter()
            .find(|c| lit.start >= c.from && lit.end <= c.to)
        {
            if !c.one_text && at(&code, lit.start.wrapping_sub(1)) != 'b' {
                out.push(hit(Form::NameList, c.name.clone()));
            }
        } else if let Some(table) = insert_table(&code, lit) {
            out.push(hit(Form::NameList, table));
        } else if let Some((table, open)) = list_of(&code, &b, lit) {
            local_lists
                .entry(open)
                .or_default()
                .push(hit(Form::NameList, table));
        } else if OTHER_SEARCHES.contains(&method_of_argument(&code, lit.start).as_str())
            || wrapped_comparison(&code, &b, lit.start, lit.end)
            || function_of_argument(&code, &b, lit).is_some_and(|(f, n)| {
                shared
                    .comparing_fns
                    .get(&f)
                    .is_some_and(|at| at.contains(&n))
            })
        {
            out.push(hit(Form::OtherComparison, String::new()));
        }
    }
    // one name in brackets is an argument in list form (`starts_with(&["x"])`), two or more are a list
    out.extend(local_lists.into_values().filter(|l| l.len() > 1).flatten());
    // a table of diagnostic codes describes messages, not programs
    let code_tables: BTreeSet<String> = out
        .iter()
        .filter(|h| h.form == Form::NameList && is_diagnostic_code(&h.text))
        .map(|h| h.table.clone())
        .collect();
    out.retain(|h| h.form != Form::NameList || !code_tables.contains(&h.table));
    if rust_text {
        for lit in char_literals(&raw, &lits, &code) {
            if !in_test(lit.start) && is_rust_text(&lit.text) && is_searched(&code, &lit) {
                out.push(FormHit {
                    form: Form::RustTextSearch,
                    at: lit.start,
                    text: lit.text,
                    table: String::new(),
                });
            }
        }
    }
    out.extend(word_hits(
        &code,
        &b,
        shared,
        &consts,
        &name_constants(&consts, &lits, exempt),
        in_test,
    ));
    out.sort_by_key(|h| h.at);
    out
}

/// `WJ0042`, `W0007`, `E0308`.
fn is_diagnostic_code(text: &str) -> bool {
    let digits = text.trim_start_matches(|c: char| c.is_ascii_uppercase());
    let letters = &text[..text.len() - digits.len()];
    matches!(letters, "WJ" | "W" | "E")
        && digits.len() == 4
        && digits.chars().all(|c| c.is_ascii_digit())
}

/// Calls of the shared name tests, and comparisons with a name constant.
fn word_hits(
    code: &[char],
    b: &Brackets,
    shared: &SharedNames,
    consts: &[Constant],
    own_names: &BTreeSet<String>,
    in_test: &dyn Fn(usize) -> bool,
) -> Vec<FormHit> {
    let mut out = Vec::new();
    let mut previous = String::new();
    let mut i = 0;
    while i < code.len() {
        let w = word_at(code, i);
        if w.is_empty() {
            i += 1;
            continue;
        }
        let (start, end) = (i, i + w.chars().count());
        i = end;
        let declared = previous == "fn";
        previous = w.clone();
        if in_test(start) {
            continue;
        }
        let form = if NAME_TESTS.contains(&w.as_str())
            && at(code, skip_blank(code, end)) == '('
            && !declared
        {
            Form::NameTestCall
        } else if shared.name_constants.contains(&w)
            // a constant of the same name in this file is the one that is meant
            && !consts.iter().any(|c| c.name == w && !own_names.contains(&w))
            && (word_comparison(code, b, start, end) || starts_at(code, skip_blank(code, end), "=>"))
        {
            Form::OtherComparison
        } else {
            continue;
        };
        out.push(FormHit {
            form,
            at: start,
            text: w,
            table: String::new(),
        });
    }
    out
}
