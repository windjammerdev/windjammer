//! Release migrations: the rules of `migrations/to-X.Y.Z.wj`, one data file per release, and the engine that applies
//! them to source text (`wj fix --to`, and through [`removed_names`] the std renames of `wj fix` and
//! `wj check --fix`).
//!
//! A rule file is a Windjammer program read by the normal lexer and parser: its `RULES` constant is a list of struct
//! literals, one per rule (`Rename`, `Module`, `Method`, `Note`; the file's header documents the fields). The loader
//! walks that literal; it never evaluates anything.

use crate::parser::{Expression, Item, Literal};
use facts::{Facts, Verdict};
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

mod facts;
pub mod removed_names;

/// Every release that has a rule file, oldest first: (version, file text). `tests/migrations_test.rs` fails when a
/// file under `migrations/` is missing here.
pub const RELEASES: &[(&str, &str)] = &[("0.50.0", include_str!("../../migrations/to-0.50.0.wj"))];

/// Where a [`Rule::Note`] matches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// `at(..)`: a call of the std function or `Type::method` path `at`.
    Call,
    /// `at { .. }`: the word `at` opening a block.
    Block,
    /// The text `at` anywhere in code.
    Token,
}

/// One migration rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rule {
    /// A call of the std function (`std::test::assert_is_ok`) or `Type::method` path `from` becomes `to`.
    Rename {
        id: String,
        from: String,
        to: String,
        drop_ref_arg: bool,
    },
    /// A std module path `from` becomes `to`.
    Module {
        id: String,
        from: String,
        to: String,
    },
    /// The method `from` called on a receiver of shape `receiver` becomes `to`.
    Method {
        id: String,
        receiver: String,
        from: String,
        to: String,
    },
    /// No mechanical rewrite: every `at` is reported with `message`.
    Note {
        id: String,
        at: String,
        shape: Shape,
        message: String,
    },
}

impl Rule {
    pub fn id(&self) -> &str {
        match self {
            Rule::Rename { id, .. }
            | Rule::Module { id, .. }
            | Rule::Method { id, .. }
            | Rule::Note { id, .. } => id,
        }
    }
}

/// The receiver shapes a [`Rule::Method`] can name.
pub const RECEIVERS: &[&str] = &["range"];

/// A `Type::method` path (`String::from_utf8`): (type, method). A std function path (`std::test::x`) is not one.
pub fn owner_path(path: &str) -> Option<(&str, &str)> {
    let (owner, name) = path.rsplit_once("::")?;
    (!owner.contains("::") && owner.starts_with(|c: char| c.is_ascii_uppercase()))
        .then_some((owner, name))
}

/// A std path's last segment (`std::test::assert_ok` -> `assert_ok`).
fn last(path: &str) -> &str {
    path.rsplit("::").next().unwrap_or(path)
}

/// How a rewrite to `to` is spelled, and the `use` line it needs: a std function in its own module is its bare name
/// (`assert_ok`); a function of another module is `module.function` with `use std::module`.
pub fn written(from: &str, to: &str) -> (String, Option<String>) {
    let (to_mod, to_name) = to.rsplit_once("::").unwrap_or(("", to));
    let from_mod = from.rsplit_once("::").map(|(m, _)| m).unwrap_or("");
    if owner_path(from).is_none() && to_mod == from_mod {
        return (to_name.to_string(), None);
    }
    (
        format!("{}.{to_name}", last(to_mod)),
        Some(to_mod.to_string()),
    )
}

/// The rules of one rule file. `name` is used in errors.
pub fn parse_rules(name: &str, text: &str) -> Result<Vec<Rule>, String> {
    let (n, t) = (name.to_string(), text.to_string());
    let parsed = std::panic::catch_unwind(move || {
        let tokens = crate::lexer::Lexer::new(&t).tokenize_with_locations();
        let mut parser = crate::parser::Parser::new_with_source(tokens, n, t.clone());
        parser.parse().map_err(|e| e.to_string()).map(|program| {
            let value = program.items.iter().find_map(|i| match i {
                Item::Const { name, value, .. } if name == "RULES" => Some(*value),
                _ => None,
            });
            value.map(rules_of)
        })
    })
    .map_err(|_| format!("{name}: does not parse"))?;
    match parsed {
        Err(e) => Err(format!("{name}: does not parse: {e}")),
        Ok(None) => Err(format!("{name}: no `RULES` constant")),
        Ok(Some(rules)) => {
            let rules = rules.map_err(|e| format!("{name}: {e}"))?;
            let mut seen = HashSet::new();
            for r in &rules {
                if !seen.insert(r.id().to_string()) {
                    return Err(format!("{name}: rule id `{}` is used twice", r.id()));
                }
            }
            Ok(rules)
        }
    }
}

fn rules_of(value: &Expression<'_>) -> Result<Vec<Rule>, String> {
    let Expression::Array { elements, .. } = value else {
        return Err("`RULES` is not a list `[..]`".to_string());
    };
    elements
        .iter()
        .enumerate()
        .map(|(n, e)| rule_of(n + 1, e))
        .collect()
}

fn rule_of(n: usize, e: &Expression<'_>) -> Result<Rule, String> {
    let at = format!("rule {n}");
    let Expression::StructLiteral { name, fields, .. } = e else {
        return Err(format!(
            "{at} is not a struct literal such as `Rename {{ .. }}`"
        ));
    };
    let allowed: &[&str] = match name.as_str() {
        "Rename" => &["id", "from", "to", "drop_ref_arg"],
        "Module" => &["id", "from", "to"],
        "Method" => &["id", "receiver", "from", "to"],
        "Note" => &["id", "at", "shape", "message"],
        other => {
            return Err(format!(
                "{at}: unknown rule kind `{other}` (expected Rename, Module, Method or Note)"
            ))
        }
    };
    for (f, _) in fields {
        if !allowed.contains(&f.as_str()) {
            return Err(format!(
                "{at}: `{name}` has no field `{f}` (fields: {})",
                allowed.join(", ")
            ));
        }
    }
    let field = |f: &str| fields.iter().find(|(n, _)| n == f).map(|(_, v)| *v);
    let text = |f: &str| -> Result<Option<String>, String> {
        match field(f) {
            None => Ok(None),
            Some(Expression::Literal {
                value: Literal::String(s),
                ..
            }) if !s.is_empty() => Ok(Some(s.clone())),
            Some(_) => Err(format!(
                "{at}: `{name}.{f}` is not a non-empty string literal"
            )),
        }
    };
    let req = |f: &str| -> Result<String, String> {
        text(f)?.ok_or_else(|| format!("{at}: `{name}` needs `{f}`"))
    };
    let id = req("id")?;
    if !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(format!("{at}: rule id `{id}` is not an identifier (it names the directory tests/migrations/{id})"));
    }
    match name.as_str() {
        "Rename" => {
            let drop_ref_arg = match field("drop_ref_arg") {
                None => false,
                Some(Expression::Literal {
                    value: Literal::Bool(b),
                    ..
                }) => *b,
                Some(_) => {
                    return Err(format!(
                        "{at}: `Rename.drop_ref_arg` is not `true` or `false`"
                    ))
                }
            };
            let (from, to) = (req("from")?, req("to")?);
            let std_fn = |p: &str| p.starts_with("std::") && p.matches("::").count() >= 2;
            if !(std_fn(&from) || owner_path(&from).is_some()) {
                return Err(format!("{at}: `{from}` is neither a std function path (`std::m::f`) nor `Type::method`"));
            }
            if !std_fn(&to) {
                return Err(format!(
                    "{at}: `{to}` is not a std function path (`std::m::f`)"
                ));
            }
            Ok(Rule::Rename {
                id,
                from,
                to,
                drop_ref_arg,
            })
        }
        "Module" => {
            let (from, to) = (req("from")?, req("to")?);
            for p in [&from, &to] {
                if !p.starts_with("std::") || p.matches("::").count() != 1 {
                    return Err(format!("{at}: `{p}` is not a std module path (`std::m`)"));
                }
            }
            Ok(Rule::Module { id, from, to })
        }
        "Method" => {
            let receiver = req("receiver")?;
            if !RECEIVERS.contains(&receiver.as_str()) {
                return Err(format!(
                    "{at}: unknown receiver `{receiver}` (expected one of: {})",
                    RECEIVERS.join(", ")
                ));
            }
            Ok(Rule::Method {
                id,
                receiver,
                from: req("from")?,
                to: req("to")?,
            })
        }
        _ => {
            let shape = match text("shape")?.as_deref() {
                None | Some("call") => Shape::Call,
                Some("block") => Shape::Block,
                Some("token") => Shape::Token,
                Some(s) => {
                    return Err(format!(
                        "{at}: unknown shape `{s}` (expected call, block or token)"
                    ))
                }
            };
            Ok(Rule::Note {
                id,
                at: req("at")?,
                shape,
                message: req("message")?,
            })
        }
    }
}

/// A release version `X.Y.Z` (a leading `v` and a two-part `X.Y` are accepted).
pub fn parse_version(v: &str) -> Option<(u64, u64, u64)> {
    let v = v.trim().trim_start_matches('v');
    let parts: Vec<&str> = v.split('.').collect();
    let num = |s: &str| {
        (!s.is_empty() && s.chars().all(|c| c.is_ascii_digit()))
            .then(|| s.parse().ok())
            .flatten()
    };
    match parts.as_slice() {
        [a, b] => Some((num(a)?, num(b)?, 0)),
        [a, b, c] => Some((num(a)?, num(b)?, num(c)?)),
        _ => None,
    }
}

/// The rule files in (`from`, `to`], oldest first, with their rules.
pub fn chain(
    from: (u64, u64, u64),
    to: (u64, u64, u64),
) -> Result<Vec<(&'static str, Vec<Rule>)>, String> {
    RELEASES
        .iter()
        .filter(|(v, _)| parse_version(v).is_some_and(|v| v > from && v <= to))
        .map(|(v, text)| Ok((*v, parse_rules(&format!("migrations/to-{v}.wj"), text)?)))
        .collect()
}

/// Every embedded rule, oldest release first (the std renames `wj fix` and `wj check --fix` know).
pub fn all_rules() -> &'static [Rule] {
    static ALL: LazyLock<Vec<Rule>> = LazyLock::new(|| {
        RELEASES
            .iter()
            .flat_map(|(v, text)| {
                parse_rules(&format!("migrations/to-{v}.wj"), text).unwrap_or_else(|e| {
                    panic!("embedded rule file is invalid (tests/migrations_test.rs): {e}")
                })
            })
            .collect()
    });
    &ALL
}

/// A place a [`Rule::Note`] matched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteHit {
    pub line: usize,
    pub column: usize,
    pub id: String,
    pub message: String,
}

/// The result of [`apply`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Applied {
    pub text: String,
    /// Renames made (a dropped `&` is part of its rename and not counted).
    pub rewrites: usize,
    /// The ids of the rules that rewrote something, in source order (one per rewrite).
    pub fired: Vec<String>,
    pub notes: Vec<NoteHit>,
}

fn is_ident(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Byte ranges of source text that is code (outside strings, chars and comments).
pub(crate) fn code_spans(src: &str) -> Vec<(usize, usize)> {
    let b = src.as_bytes();
    let (mut spans, mut start, mut i) = (Vec::new(), 0usize, 0usize);
    let close = |spans: &mut Vec<(usize, usize)>, start: usize, end: usize| {
        if end > start {
            spans.push((start, end));
        }
    };
    while i < b.len() {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'/') => {
                close(&mut spans, start, i);
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
                start = i;
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                close(&mut spans, start, i);
                i += 2;
                while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                    i += 1;
                }
                i = (i + 2).min(b.len());
                start = i;
            }
            b'"' => {
                close(&mut spans, start, i);
                i += 1;
                let mut depth = 0usize;
                while i < b.len() {
                    match b[i] {
                        b'\\' => i += 1,
                        b'$' if depth == 0 && b.get(i + 1) == Some(&b'{') => {
                            depth = 1;
                            i += 1;
                        }
                        b'{' if depth > 0 => depth += 1,
                        b'}' if depth > 0 => depth -= 1,
                        b'"' if depth == 0 => break,
                        _ => {}
                    }
                    i += 1;
                }
                i = (i + 1).min(b.len());
                start = i;
            }
            b'\''
                if b.get(i + 2) == Some(&b'\'')
                    || (b.get(i + 1) == Some(&b'\\') && b.get(i + 3) == Some(&b'\'')) =>
            {
                close(&mut spans, start, i);
                i += if b.get(i + 1) == Some(&b'\\') { 4 } else { 3 };
                start = i;
            }
            _ => i += 1,
        }
    }
    close(&mut spans, start, b.len().min(i));
    spans
}

/// Whether the parenthesised group that ends at `close` (a `)`) holds a range (`..` at its top level).
fn paren_group_is_range(b: &[u8], close: usize) -> bool {
    let mut depth = 0usize;
    let mut i = close;
    loop {
        match b[i] {
            b')' | b']' | b'}' => depth += 1,
            b'(' | b'[' | b'{' => {
                depth -= 1;
                if depth == 0 {
                    return b[i + 1..close].windows(2).enumerate().any(|(k, w)| {
                        w == b".." && {
                            // top level only: count unmatched openers between the group start and the dots
                            let inner = &b[i + 1..i + 1 + k];
                            let opens = inner
                                .iter()
                                .filter(|c| matches!(c, b'(' | b'[' | b'{'))
                                .count();
                            let closes = inner
                                .iter()
                                .filter(|c| matches!(c, b')' | b']' | b'}'))
                                .count();
                            opens == closes
                        }
                    });
                }
            }
            _ => {}
        }
        if i == 0 {
            return false;
        }
        i -= 1;
    }
}

/// Byte offset where a new `use` line goes: before the first `use`, else after the leading comments.
pub fn import_offset(src: &str) -> usize {
    let mut at = 0;
    for line in src.split_inclusive('\n') {
        if line.starts_with("use ") {
            return at;
        }
        at += line.len();
    }
    at = 0;
    for line in src.split_inclusive('\n') {
        let t = line.trim_start();
        if !(t.starts_with("//") || t.trim().is_empty()) {
            break;
        }
        at += line.len();
    }
    at
}

fn line_col(src: &str, at: usize) -> (usize, usize) {
    let before = &src[..at];
    let line = before.matches('\n').count() + 1;
    let col = before.len() - before.rfind('\n').map(|p| p + 1).unwrap_or(0) + 1;
    (line, col)
}

/// What is written before a word: how the word is reached.
#[derive(Debug, PartialEq, Eq)]
enum Before<'s> {
    /// Nothing: the word starts a path.
    Bare,
    /// `a::b::word`: the segments before the word.
    Path(Vec<&'s str>),
    /// `h.word`: a plain name before a dot (a module function `h.f(..)`, or a method of the value `h`).
    Dot(&'s str),
    /// Anything else that ends in `.` or `::` (a method of an expression, `<T>::f`).
    Other,
}

fn ident_start(b: &[u8], end: usize) -> usize {
    let mut s = end;
    while s > 0 && is_ident(b[s - 1]) {
        s -= 1;
    }
    s
}

/// How the word that starts at `i` is reached (see [`Before`]).
fn before_word(src: &str, i: usize) -> Before<'_> {
    let b = src.as_bytes();
    let plain = |s: usize, end: usize| s < end && !b[s].is_ascii_digit();
    if i >= 2 && &b[i - 2..i] == b"::" {
        let mut segs = Vec::new();
        let mut end = i - 2;
        loop {
            let s = ident_start(b, end);
            if !plain(s, end) {
                return Before::Other;
            }
            segs.push(&src[s..end]);
            if s >= 2 && &b[s - 2..s] == b"::" {
                end = s - 2;
                continue;
            }
            if s >= 1 && b[s - 1] == b'.' {
                return Before::Other;
            }
            segs.reverse();
            return Before::Path(segs);
        }
    }
    if i >= 1 && b[i - 1] == b'.' {
        let end = i - 1;
        let s = ident_start(b, end);
        if !plain(s, end) || (s >= 1 && matches!(b[s - 1], b'.' | b':')) {
            return Before::Other;
        }
        return Before::Dot(&src[s..end]);
    }
    let t = src[..i].trim_end();
    if t.ends_with('.') || t.ends_with("::") {
        return Before::Other;
    }
    Before::Bare
}

/// Whether `text` ends with the whole word `word`.
fn ends_with_word(text: &str, word: &str) -> bool {
    text.strip_suffix(word)
        .is_some_and(|rest| !rest.bytes().last().is_some_and(is_ident))
}

/// The callee a call of `word`, reached as `written`, is known by to the resolver (`assert_gte`,
/// `testing::assert_eq`; `m.f(..)` is `m::f` when the resolver saw a module function there). `None`: not a function
/// call (a method of a value).
fn call_key(written: &Before<'_>, word: &str, facts: Option<&Facts>) -> Option<String> {
    match written {
        Before::Bare => Some(word.to_string()),
        Before::Path(segs) => Some(format!("{}::{word}", segs.join("::"))),
        Before::Dot(head) => {
            let key = format!("{head}::{word}");
            facts
                .is_some_and(|f| f.calls.contains_key(&key))
                .then_some(key)
        }
        Before::Other => None,
    }
}

/// The `&` that opens the first argument of the call whose name ends at `j`, unless it is `&&` or `&mut`: a
/// `drop_ref_arg` rename drops it.
fn dropped_ref(src: &str, j: usize) -> Option<usize> {
    let rest = &src[j..];
    let open = j + (rest.len() - rest.trim_start().len());
    let arg = open + 1;
    let at = arg + (src[arg..].len() - src[arg..].trim_start().len());
    if src.as_bytes().get(at) != Some(&b'&') {
        return None;
    }
    let tail = src[at + 1..].trim_start();
    let kept = tail.starts_with('&')
        || tail
            .strip_prefix("mut")
            .is_some_and(|r| !r.bytes().next().is_some_and(is_ident));
    (!kept).then_some(at)
}

/// How a site is decided.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Kind {
    /// A call the resolver saw, known by the key.
    Call,
    /// `Owner.name(..)`: decided by whether `Owner` is the prelude type.
    OwnerDot(String),
    /// The std module written from the std root (`std::testing`).
    StdPath,
    /// A module head of calls the resolver saw (`testing` in `testing::assert_eq(..)`), known by the key.
    HeadOfCall,
    /// A module head no call says anything about (`testing::Kind`, a `use`): its meaning in the root module.
    Head(String),
}

/// A place in the text a rule names.
struct Site<'r> {
    rule: &'r Rule,
    /// The written word and the end of the text a rewrite replaces.
    at: usize,
    word_end: usize,
    end: usize,
    key: String,
    kind: Kind,
}

/// A word of the text (`src[i..j]`, in the code span that ends at `hi`) and how it is reached.
struct Word<'s> {
    src: &'s str,
    i: usize,
    j: usize,
    hi: usize,
    is_call: bool,
    /// The word follows `fn`: it is declared here, not called.
    defines: bool,
    written: Before<'s>,
}

/// The site of `rule` when the word is a call of the std function or `Type::method` path `path`.
fn call_site<'r>(
    rule: &'r Rule,
    path: &str,
    w: &Word<'_>,
    facts: Option<&Facts>,
) -> Option<Site<'r>> {
    let word = &w.src[w.i..w.j];
    match owner_path(path) {
        Some((owner, name)) => {
            if word != owner || w.written != Before::Bare {
                return None;
            }
            let sep = owner_call(&w.src[w.j..w.hi], name)?;
            let kind = if sep == 1 {
                Kind::OwnerDot(owner.to_string())
            } else {
                Kind::Call
            };
            Some(Site {
                rule,
                at: w.i,
                word_end: w.j,
                end: w.j + sep + name.len(),
                key: format!("{owner}::{name}"),
                kind,
            })
        }
        None => {
            if word != last(path) || !w.is_call || w.defines {
                return None;
            }
            Some(Site {
                rule,
                at: w.i,
                word_end: w.j,
                end: w.j,
                key: call_key(&w.written, word, facts)?,
                kind: Kind::Call,
            })
        }
    }
}

/// The names a file must contain for any [`Rule::Rename`], [`Rule::Module`] or call [`Rule::Note`] to have a site: no
/// file without one is parsed.
fn may_have_sites(rules: &[Rule], src: &str) -> bool {
    rules.iter().any(|r| {
        let word = match r {
            Rule::Rename { from, .. } => owner_path(from).map_or(last(from), |(o, _)| o),
            Rule::Module { from, .. } => last(from),
            Rule::Note {
                at,
                shape: Shape::Call,
                ..
            } => owner_path(at).map_or(last(at), |(o, _)| o),
            _ => return false,
        };
        src.contains(word)
    })
}

/// Apply `rules` to `src` in one pass. Idempotent; strings, chars and comments are never touched. Every rename acts on
/// what the resolver says the written name is (the `facts` module): the std item the rule names is rewritten, anything else (the
/// program's own function, a local, another library's import, a module of the program) is left alone, and a site that
/// cannot be resolved (a glob import that may provide it, a file that does not parse) is reported as a note, never
/// guessed.
pub fn apply(rules: &[Rule], src: &str) -> Applied {
    let b = src.as_bytes();
    let heads: Vec<String> = rules
        .iter()
        .filter_map(|r| match r {
            Rule::Module { from, .. } => Some(last(from).to_string()),
            _ => None,
        })
        .collect();
    let facts = may_have_sites(rules, src)
        .then(|| facts::facts(src, &heads))
        .flatten();
    let facts = facts.as_ref();
    // (start, end, replacement, rule id): an empty replacement is a dropped `&` and carries no id
    let mut edits: Vec<(usize, usize, String, &str)> = Vec::new();
    let mut imports: Vec<String> = Vec::new();
    let mut notes = Vec::new();
    let mut sites: Vec<Site> = Vec::new();
    let spans = code_spans(src);
    for &(lo, hi) in &spans {
        for r in rules {
            if let Rule::Note {
                id,
                at,
                shape: Shape::Token,
                message,
            } = r
            {
                let mut from = lo;
                while let Some(k) = src[from..hi].find(at.as_str()) {
                    let (line, column) = line_col(src, from + k);
                    notes.push(NoteHit {
                        line,
                        column,
                        id: id.clone(),
                        message: message.clone(),
                    });
                    from += k + at.len();
                }
            }
        }
        let mut i = lo;
        while i < hi {
            if !is_ident(b[i]) || (i > 0 && is_ident(b[i - 1])) {
                i += 1;
                continue;
            }
            let mut j = i;
            while j < hi && is_ident(b[j]) {
                j += 1;
            }
            let word = &src[i..j];
            let before = src[..i].trim_end();
            let after = src[j..hi].trim_start();
            let is_call = after.starts_with('(');
            let is_method = before.ends_with('.');
            let w = Word {
                src,
                i,
                j,
                hi,
                is_call,
                defines: ends_with_word(before, "fn"),
                written: before_word(src, i),
            };
            for r in rules {
                match r {
                    Rule::Rename { from, .. } => sites.extend(call_site(r, from, &w, facts)),
                    Rule::Note {
                        at,
                        shape: Shape::Call,
                        ..
                    } => sites.extend(call_site(r, at, &w, facts)),
                    Rule::Module { from, .. } if word == last(from) => {
                        let site = |key: String, kind: Kind| Site {
                            rule: r,
                            at: i,
                            word_end: j,
                            end: j,
                            key,
                            kind,
                        };
                        match &w.written {
                            Before::Path(segs) if segs.len() == 1 && segs[0] == "std" => {
                                sites.push(site(format!("std::{word}"), Kind::StdPath))
                            }
                            Before::Bare => {
                                let rest = &src[j..hi];
                                if let Some(tail) = rest.strip_prefix("::") {
                                    // the whole path written from this head: `testing::Kind::new`
                                    let mut key = word.to_string();
                                    let mut t = tail;
                                    loop {
                                        let n = t.bytes().take_while(|c| is_ident(*c)).count();
                                        if n == 0 {
                                            break;
                                        }
                                        key = format!("{key}::{}", &t[..n]);
                                        match t[n..].strip_prefix("::") {
                                            Some(more) => t = more,
                                            None => break,
                                        }
                                    }
                                    let known = facts.is_some_and(|f| f.calls.contains_key(&key));
                                    let kind = if known {
                                        Kind::HeadOfCall
                                    } else {
                                        Kind::Head(word.to_string())
                                    };
                                    sites.push(site(key, kind));
                                } else if let Some(tail) = rest.strip_prefix('.') {
                                    // `testing.assert_eq(..)`: a module function call when the resolver saw one
                                    let n = tail.bytes().take_while(|c| is_ident(*c)).count();
                                    let key = format!("{word}::{}", &tail[..n]);
                                    if n > 0 && facts.is_some_and(|f| f.calls.contains_key(&key)) {
                                        sites.push(site(key, Kind::HeadOfCall));
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                    Rule::Method {
                        id,
                        receiver,
                        from,
                        to,
                    } if receiver == "range" && is_method && is_call && word == from => {
                        let dot = src[..i].trim_end().len() - 1;
                        let recv_end = src[..dot].trim_end().len();
                        if recv_end > 0
                            && b[recv_end - 1] == b')'
                            && paren_group_is_range(b, recv_end - 1)
                        {
                            edits.push((i, j, to.clone(), id));
                        }
                    }
                    Rule::Note {
                        id,
                        at,
                        shape: Shape::Block,
                        message,
                    } if word == at && !is_method && after.starts_with('{') => {
                        let (line, column) = line_col(src, i);
                        notes.push(NoteHit {
                            line,
                            column,
                            id: id.clone(),
                            message: message.clone(),
                        });
                    }
                    _ => {}
                }
            }
            i = j;
        }
    }
    // a call's verdict counts every place the text writes it against the calls the resolver saw
    let mut written_calls: HashMap<(&str, &str), usize> = HashMap::new();
    for s in sites
        .iter()
        .filter(|s| matches!(s.kind, Kind::Call | Kind::HeadOfCall))
    {
        *written_calls
            .entry((s.rule.id(), s.key.as_str()))
            .or_default() += 1;
    }
    for s in &sites {
        let count = written_calls
            .get(&(s.rule.id(), s.key.as_str()))
            .copied()
            .unwrap_or(0);
        let verdict = match facts {
            None => Verdict::Unsure,
            Some(f) => match (&s.kind, s.rule) {
                (Kind::OwnerDot(owner), _) => f.owner_dot(owner),
                (Kind::Call, Rule::Rename { from, to, .. }) => {
                    f.rename(rules, &s.key, from, to, count)
                }
                (Kind::Call, Rule::Note { at, .. }) => f.rename(rules, &s.key, at, at, count),
                (Kind::StdPath, _) => Verdict::Rewrite,
                (Kind::HeadOfCall, Rule::Module { from, .. }) => f
                    .head_of_calls(&s.key, from, count)
                    .unwrap_or(Verdict::Unsure),
                (Kind::Head(head), Rule::Module { from, .. }) => f.head(head, from),
                _ => Verdict::Unsure,
            },
        };
        let (line, column) = line_col(src, s.at);
        let mut note = |id: &str, message: String| {
            notes.push(NoteHit {
                line,
                column,
                id: id.to_string(),
                message,
            })
        };
        match (s.rule, verdict) {
            (_, Verdict::Keep) => {}
            (
                Rule::Rename {
                    id,
                    from,
                    to,
                    drop_ref_arg,
                },
                Verdict::Rewrite,
            ) => {
                let (new, import) = written(from, to);
                edits.push((s.at, s.end, new, id));
                imports.extend(import);
                if *drop_ref_arg && s.end == s.word_end {
                    if let Some(at) = dropped_ref(src, s.word_end) {
                        edits.push((at, at + 1, String::new(), ""));
                    }
                }
            }
            (Rule::Rename { id, from, to, .. }, Verdict::Unsure) => {
                let shown = match &s.kind {
                    Kind::OwnerDot(owner) => format!("{owner}.{}", last(from)),
                    _ => s.key.clone(),
                };
                note(id, format!("`{shown}` could not be resolved to `{from}`; if it is that function, it is now `{to}`: change it by hand"));
            }
            (Rule::Module { id, to, .. }, Verdict::Rewrite) => {
                edits.push((s.at, s.word_end, last(to).to_string(), id));
            }
            (Rule::Module { id, from, to }, Verdict::Unsure) => {
                let head = &src[s.at..s.word_end];
                note(id, format!("`{head}` in `{}` could not be resolved to the module `{from}`; if it is that module, it is now `{to}`: change it by hand", s.key));
            }
            (Rule::Note { id, message, .. }, _) => note(id, message.clone()),
            _ => {}
        }
    }
    edits.sort_by_key(|e| e.0);
    notes.sort_by_key(|n| (n.line, n.column));
    let mut out = String::with_capacity(src.len());
    let mut last_end = 0;
    for (s, e, r, _) in &edits {
        out.push_str(&src[last_end..*s]);
        out.push_str(r);
        last_end = *e;
    }
    out.push_str(&src[last_end..]);
    imports.sort();
    imports.dedup();
    for m in imports.iter().rev() {
        // a rewrite was made, so the file resolved: its own imports say whether the module is already there
        if !facts.is_some_and(|f| f.imports_module(m)) {
            out.insert_str(import_offset(&out), &format!("use {m}\n"));
        }
    }
    let fired: Vec<String> = edits
        .iter()
        .filter(|e| !e.2.is_empty())
        .map(|e| e.3.to_string())
        .collect();
    Applied {
        text: out,
        rewrites: fired.len(),
        fired,
        notes,
    }
}

/// After the word `Owner`, `rest` starting `::name(` or `.name(`: the separator's length.
fn owner_call(rest: &str, name: &str) -> Option<usize> {
    ["::", "."].into_iter().find_map(|sep| {
        let tail = rest.strip_prefix(sep)?.strip_prefix(name)?;
        tail.starts_with('(').then_some(sep.len())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(text: &str) -> Result<Vec<Rule>, String> {
        parse_rules(
            "t.wj",
            &format!("pub const RULES: Vec<Rule> = [\n{text}\n]\n"),
        )
    }

    #[test]
    fn loads_every_rule_kind_with_defaults() {
        let rules = one(concat!(
            "Rename { id: \"a\", from: \"std::test::assert_gte\", to: \"std::test::assert_ge\" },\n",
            "Rename { id: \"b\", from: \"std::test::assert_is_ok\", to: \"std::test::assert_ok\", drop_ref_arg: true },\n",
            "Module { id: \"c\", from: \"std::testing\", to: \"std::test\" },\n",
            "Method { id: \"d\", receiver: \"range\", from: \"reversed\", to: \"rev\" },\n",
            "Note { id: \"e\", at: \"String::x\", message: \"m\" },\n",
            "Note { id: \"f\", at: \"<-\", shape: \"token\", message: \"m\" },",
        ))
        .unwrap();
        assert_eq!(rules.len(), 6);
        assert!(matches!(
            &rules[0],
            Rule::Rename {
                drop_ref_arg: false,
                ..
            }
        ));
        assert!(matches!(
            &rules[1],
            Rule::Rename {
                drop_ref_arg: true,
                ..
            }
        ));
        assert!(matches!(
            &rules[4],
            Rule::Note {
                shape: Shape::Call,
                ..
            }
        ));
        assert!(matches!(
            &rules[5],
            Rule::Note {
                shape: Shape::Token,
                ..
            }
        ));
    }

    #[test]
    fn rejects_malformed_rules_naming_the_rule() {
        let err = |t: &str| one(t).unwrap_err();
        assert!(err("Bogus { id: \"a\" }").contains("unknown rule kind `Bogus`"));
        assert!(err("Rename { id: \"a\", from: \"std::test::x\" }").contains("`Rename` needs `to`"));
        assert!(err(
            "Rename { id: \"a\", from: \"std::test::x\", to: \"std::test::y\", extra: \"z\" }"
        )
        .contains("has no field `extra`"));
        assert!(err("Rename { id: \"a\", from: \"std::test::x\", to: 3 }")
            .contains("not a non-empty string literal"));
        assert!(
            err("Rename { id: \"a\", from: \"x\", to: \"std::test::y\" }")
                .contains("neither a std function path")
        );
        // each path is checked, `to` as much as `from` (red when either check is deleted)
        assert!(
            err("Rename { id: \"a\", from: \"std::test::x\", to: \"y\" }")
                .contains("`y` is not a std function path")
        );
        assert!(
            err("Rename { id: \"a\", from: \"std::test::x\", to: \"String::y\" }")
                .contains("is not a std function path")
        );
        assert!(
            err("Module { id: \"a\", from: \"std::a::b\", to: \"std::c\" }")
                .contains("`std::a::b` is not a std module path")
        );
        assert!(err("Module { id: \"a\", from: \"std::a\", to: \"c\" }")
            .contains("`c` is not a std module path"));
        assert!(
            err("Method { id: \"a\", receiver: \"list\", from: \"x\", to: \"y\" }")
                .contains("unknown receiver `list`")
        );
        assert!(
            err("Note { id: \"a\", at: \"x\", shape: \"loop\", message: \"m\" }")
                .contains("unknown shape `loop`")
        );
        assert!(
            err("Note { id: \"a-b\", at: \"x\", message: \"m\" }").contains("is not an identifier")
        );
        assert!(err("Note { id: \"a\", at: \"x\", message: \"m\" },\nNote { id: \"a\", at: \"y\", message: \"m\" }").contains("used twice"));
        assert!(
            err("Note { id: \"a\", at: \"x\", message: \"m\" },\nBogus { id: \"b\" }")
                .starts_with("t.wj: rule 2: unknown rule kind")
        );
    }

    #[test]
    fn rejects_files_without_a_rule_list() {
        assert!(parse_rules("t.wj", "fn main() {}\n")
            .unwrap_err()
            .contains("no `RULES` constant"));
        assert!(parse_rules("t.wj", "pub const RULES: int = 1\n")
            .unwrap_err()
            .contains("not a list"));
        assert!(parse_rules("t.wj", "pub const RULES: Vec<Rule> = [1]\n")
            .unwrap_err()
            .contains("not a struct literal"));
        assert!(parse_rules("t.wj", "fn main( {\n")
            .unwrap_err()
            .contains("does not parse"));
    }

    #[test]
    fn every_embedded_rule_file_loads() {
        for (v, text) in RELEASES {
            assert!(parse_version(v).is_some(), "{v}");
            let rules = parse_rules(v, text).unwrap();
            assert!(!rules.is_empty(), "{v}");
        }
        assert!(!all_rules().is_empty());
    }

    #[test]
    fn versions_and_chains() {
        assert_eq!(parse_version("v0.49"), Some((0, 49, 0)));
        assert_eq!(parse_version("0.50.0"), Some((0, 50, 0)));
        assert_eq!(parse_version("0.50.x"), None);
        assert_eq!(parse_version("1"), None);
        assert_eq!(chain((0, 49, 0), (0, 50, 0)).unwrap().len(), 1);
        assert!(chain((0, 50, 0), (0, 50, 0)).unwrap().is_empty());
        assert!(chain((0, 48, 0), (0, 49, 0)).unwrap().is_empty());
    }

    #[test]
    fn notes_report_without_rewriting() {
        let rules = one(concat!(
            "Note { id: \"lossy\", at: \"String::from_utf8_lossy\", message: \"m1\" },\n",
            "Note { id: \"thread\", at: \"thread\", shape: \"block\", message: \"m2\" },\n",
            "Note { id: \"arrow\", at: \"<-\", shape: \"token\", message: \"m3\" },",
        ))
        .unwrap();
        let src = "fn f() {\n    let s = String::from_utf8_lossy(b)\n    thread { ch <- 1 }\n    // thread { }\n    let t = \"<-\"\n}\n";
        let out = apply(&rules, src);
        assert_eq!(out.text, src);
        assert_eq!(out.rewrites, 0);
        let got: Vec<(usize, usize, &str)> = out
            .notes
            .iter()
            .map(|n| (n.line, n.column, n.id.as_str()))
            .collect();
        assert_eq!(
            got,
            vec![(2, 13, "lossy"), (3, 5, "thread"), (3, 17, "arrow")]
        );
    }

    /// The embedded rule files, as `wj fix` applies them.
    fn fix(src: &str) -> Applied {
        apply(all_rules(), src)
    }

    fn ids(out: &Applied) -> Vec<&str> {
        out.notes.iter().map(|n| n.id.as_str()).collect()
    }

    /// Red at 5860475: a bare `assert_gte` followed by `(` was renamed whatever the name meant; here the resolver
    /// says it is `mylib::assert_gte`, and the same for a path into another library.
    #[test]
    fn an_imported_same_named_function_from_another_library_is_not_renamed() {
        let src = "use mylib::assert_gte\n\nfn t() {\n    assert_gte(1, 2)\n    otherlib::assert_lte(1, 2)\n}\n";
        let out = fix(src);
        assert_eq!(out.text, src);
        assert_eq!(out.rewrites, 0);
        assert!(out.notes.is_empty(), "{:?}", ids(&out));
    }

    /// Red at 5860475: the module rule fired in any file whose text held `std::testing` (here a comment), then
    /// rewrote every `testing::` head; the resolver says this `testing` is the program's own module.
    #[test]
    fn a_user_module_with_a_matching_prefix_is_not_rewritten() {
        let src = "// not std::testing: our own\nmod testing {\n    pub fn helper() -> int {\n        1\n    }\n}\n\nfn t() -> int {\n    testing::helper()\n}\n";
        let out = fix(src);
        assert_eq!(out.text, src);
        assert_eq!(out.rewrites, 0);
        assert!(out.notes.is_empty(), "{:?}", ids(&out));
    }

    /// Red at 5860475: the import was skipped when the text held `std::encoding` anywhere, a comment included; now
    /// only a `use` the resolver reads counts.
    #[test]
    fn a_comment_containing_the_module_path_does_not_suppress_the_import() {
        let src = "// decoded with std::encoding\n\nfn t(b: Vec<u8>) -> string {\n    match String::from_utf8(b) {\n        Ok(s) => s,\n        Err(_) => \"\",\n    }\n}\n";
        let out = fix(src);
        assert_eq!(
            out.text,
            "// decoded with std::encoding\n\nuse std::encoding\nfn t(b: Vec<u8>) -> string {\n    match encoding.utf8_decode(b) {\n        Ok(s) => s,\n        Err(_) => \"\",\n    }\n}\n"
        );
        assert_eq!(out.rewrites, 1);
        // an import the file has is not added twice
        let has = "use std::encoding\n\nfn t(b: Vec<u8>) -> string {\n    match String::from_utf8(b) {\n        Ok(s) => s,\n        Err(_) => \"\",\n    }\n}\n";
        assert_eq!(fix(has).text.matches("use std::encoding").count(), 1);
    }

    /// Red at 5860475: the `&` was kept when the next byte was `m`, so `&my_result` kept it; only `&mut ` and `&&` keep
    /// it now.
    #[test]
    fn a_reference_to_a_name_starting_with_m_loses_its_ampersand() {
        let src = "fn t() {\n    assert_is_ok(&my_result)\n    assert_is_some(&mutable)\n    assert_is_err(&mut r)\n    assert_is_none(& &r)\n}\n";
        let out = fix(src);
        assert_eq!(
            out.text,
            "fn t() {\n    assert_ok(my_result)\n    assert_some(mutable)\n    assert_err(&mut r)\n    assert_none(& &r)\n}\n"
        );
        assert_eq!(out.rewrites, 4);
    }

    /// A site the resolver cannot place is a note, never a guess: a glob import that may provide the name, or a file
    /// that does not parse (red at 5860475, which renamed both). A std glob is std's.
    #[test]
    fn an_unresolved_site_is_a_note_and_a_std_glob_is_std() {
        let glob = "use mylib::*\n\nfn t() {\n    assert_gte(1, 2)\n}\n";
        let out = fix(glob);
        assert_eq!(out.text, glob);
        assert_eq!(ids(&out), vec!["assert_gte"]);
        let broken = "fn t( {\n    assert_gte(1, 2)\n";
        let out = fix(broken);
        assert_eq!(out.text, broken);
        assert_eq!(ids(&out), vec!["assert_gte"]);
        let std_glob = "use std::test::*\n\nfn t() {\n    assert_gte(1, 2)\n}\n";
        assert_eq!(
            fix(std_glob).text,
            "use std::test::*\n\nfn t() {\n    assert_ge(1, 2)\n}\n"
        );
    }

    /// The program's own `String` type keeps its `from_utf8`; a local named like a module is not the module.
    #[test]
    fn the_program_own_names_are_kept() {
        let own = "struct String {}\n\nimpl String {\n    fn from_utf8(b: int) -> int {\n        b\n    }\n}\n\nfn t() -> int {\n    String.from_utf8(1)\n}\n";
        assert_eq!(fix(own).text, own);
        let local = "use std::testing\n\nfn t() {\n    let testing = 3\n    testing::assert_eq(testing, 3)\n}\n";
        assert_eq!(
            fix(local).text,
            "use std::test\n\nfn t() {\n    let testing = 3\n    test::assert_eq(testing, 3)\n}\n"
        );
    }
}
