//! Finds a path written raw into generated manifest or source text, over `syn` ASTs (gate: `tests/raw_path_gate_test.rs`).
//!
//! On Windows a path is `C:\Users\...` or `\\?\C:\...`. Between the quotes of a TOML or Windjammer string `\U` is an escape, so
//! a test that formats a path there builds a manifest or a program that does not parse. `plain_paths::path_to_toml_string`
//! and `plain_paths::path_to_wj_string_literal` spell it right.
//!
//! The scan rebuilds the text that code puts together and looks at what lands between the quotes of a value. A text is a
//! list of [`Piece`]s, literal text and holes, followed through `format!`, `write!`, `concat!`, `+`, `push_str`,
//! `.replace("MARKER", ..)`, `let`, `const`, struct fields, and the calls and results of functions of the same file.
//! What a hole holds is read from how its value is made (`.display()`, `.to_str()`, `env!("CARGO_MANIFEST_DIR")`), never from a
//! variable's name. Two rules:
//!
//! - a raw path between the quotes of a value, in any text that is not prose, is a site ([`Why::RawPath`]);
//! - a TOML `path = "..."` that starts with a value the scan cannot trace to a helper or to literal text is a site too
//!   ([`Why::Untraced`]), so a new way to make a path fails instead of slipping through.
//!
//! `{:?}` is not a site: outside quotes it writes its own, with the backslashes escaped.
#![allow(dead_code)]

use proc_macro2::{TokenStream, TokenTree};
use std::collections::{BTreeMap, BTreeSet};
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{Expr, Lit, Pat};

/// The functions that spell a path for generated text. Only `tests/common/plain_paths.rs` may define them.
pub const HELPERS: [&str; 3] = [
    "path_to_toml_string",
    "path_to_wj_string_literal",
    "file_url",
];

/// What a hole in a text holds, worst last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Class {
    /// A helper's result.
    Helper,
    /// One component of a path (`file_name()`): it holds no separator.
    Name,
    /// Anything the scan does not follow.
    Untraced,
    /// A path in the operating system's own spelling.
    RawPath,
}

#[derive(Debug, Clone, PartialEq)]
enum Piece {
    Text(String),
    Hole {
        class: Class,
        line: usize,
        code: String,
    },
}

type Value = Vec<Piece>;

/// More pieces than any real template has; a longer value is cut, so a recursive function cannot grow one forever.
const MAX_PIECES: usize = 4000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Why {
    RawPath,
    Untraced,
    /// A function with a helper's name: right only in the helpers' own file.
    SecondHelper,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Site {
    pub line: usize,
    pub why: Why,
    /// The code that fills the hole.
    pub code: String,
    /// The text the hole sits in, up to the hole.
    pub text: String,
}

/// What one file showed.
#[derive(Debug, Default, Clone)]
pub struct Report {
    pub sites: BTreeSet<Site>,
    /// Texts with holes that were read.
    pub templates: usize,
    /// Lines whose value is spelled by a helper: what the scan looks at and accepts.
    pub accepted: BTreeSet<usize>,
}

/// Scans the source text of one Rust file.
pub fn scan(source: &str) -> syn::Result<Report> {
    let file = syn::parse_file(source)?;
    let mut literals = Vec::new();
    string_literals(quote::ToTokens::to_token_stream(&file), &mut literals);
    let mut facts = Facts::default();
    // Calls are read before the functions they fill, so repeat until what is known about them stops changing.
    for _ in 0..5 {
        let mut pass = Scan::new(&facts, &literals);
        pass.visit_file(&file);
        let (next, report) = (pass.next, pass.report);
        if next == facts {
            return Ok(report);
        }
        facts = next;
    }
    let mut last = Scan::new(&facts, &literals);
    last.visit_file(&file);
    Ok(last.report)
}

/// What is known about the functions, constants and struct fields of a file, by name.
#[derive(Debug, Default, Clone, PartialEq)]
struct Facts {
    args: BTreeMap<(String, usize), Value>,
    results: BTreeMap<String, Value>,
    fields: BTreeMap<String, Value>,
    consts: BTreeMap<String, Value>,
}

/// Keeps the worse of two values for the same name.
fn keep_worst<K: Ord>(map: &mut BTreeMap<K, Value>, key: K, value: Value) {
    match map.get(&key) {
        Some(old) if class_of(old) >= class_of(&value) => {}
        _ => {
            map.insert(key, value);
        }
    }
}

/// The class of a whole value: raw if any part is, otherwise that of the part it starts with. `None` is literal text.
fn class_of(v: &Value) -> Option<Class> {
    let raw = v.iter().any(|p| {
        matches!(
            p,
            Piece::Hole {
                class: Class::RawPath,
                ..
            }
        )
    });
    if raw {
        return Some(Class::RawPath);
    }
    match v
        .iter()
        .find(|p| !matches!(p, Piece::Text(t) if t.is_empty()))
    {
        Some(Piece::Hole { class, .. }) => Some(*class),
        _ => None,
    }
}

fn text(s: &str) -> Value {
    vec![Piece::Text(s.to_string())]
}

fn hole(class: Class, at: &impl Spanned, code: impl quote::ToTokens) -> Value {
    let code = code
        .to_token_stream()
        .to_string()
        .replace(" . ", ".")
        .replace(" (", "(")
        .replace("( ", "(")
        .replace(" )", ")")
        .replace(" :: ", "::")
        .replace("& ", "&")
        .replace(" !", "!");
    vec![Piece::Hole {
        class,
        line: at.span().start().line,
        code,
    }]
}

/// The literal text of a value with no holes.
fn literal(v: &Value) -> Option<String> {
    v.iter()
        .map(|p| {
            if let Piece::Text(t) = p {
                Some(t.as_str())
            } else {
                None
            }
        })
        .collect()
}

/// The value of a branch: the worst alternative.
fn worst(values: impl IntoIterator<Item = Value>) -> Option<Value> {
    let mut best: Option<Value> = None;
    for v in values {
        if best.as_ref().is_none_or(|b| class_of(&v) > class_of(b)) {
            best = Some(v);
        }
    }
    best
}

/// `template.replace(marker, with)`.
fn replace(template: &Value, marker: &str, with: &Value) -> Value {
    let mut out = Vec::new();
    for p in template {
        match p {
            Piece::Text(t) if !marker.is_empty() => {
                for (i, part) in t.split(marker).enumerate() {
                    if i > 0 {
                        out.extend(with.iter().cloned());
                    }
                    out.push(Piece::Text(part.to_string()));
                }
            }
            p => out.push(p.clone()),
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// where a hole sits in the text
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    /// Not between quotes, or between quotes in a sentence.
    Elsewhere,
    /// Between the quotes of a value (`key = "`, `call("`, `, "`, `["`).
    Value,
    /// Right after the opening quote of a TOML `path = "`.
    PathStart,
}

/// A string that has been opened in the text being read.
struct Open {
    /// What closes it.
    end: &'static str,
    /// The text before it on its line.
    before: String,
    /// Has anything come after the quote?
    filled: bool,
}

/// Reads the literal text of a value and says where each hole sits. A string closes at the end of its line (all but a TOML
/// `"""` string), so a stray quote never reaches past it.
#[derive(Default)]
struct Reader {
    /// The line up to here.
    line: String,
    /// The last character before this line that is not a space.
    before: Option<char>,
    open: Option<Open>,
}

impl Reader {
    fn read(&mut self, mut rest: &str) {
        while let Some(c) = rest.chars().next() {
            let mut taken = c.len_utf8();
            match &mut self.open {
                Some(open) if rest.starts_with(open.end) => {
                    taken = open.end.len();
                    self.open = None;
                }
                Some(open) if c == '\n' && open.end != "\"\"\"" => self.open = None,
                Some(open) => {
                    open.filled = true;
                    if c == '\\' && open.end != "'" {
                        taken += rest[1..].chars().next().map_or(0, char::len_utf8);
                    }
                }
                None => {
                    let end = if rest.starts_with("\"\"\"") {
                        "\"\"\""
                    } else if c == '"' {
                        "\""
                    } else if c == '\'' && self.line.trim_end().ends_with(['=', '[', ',']) {
                        "'" // a TOML literal string; anywhere else it is an apostrophe or a character
                    } else {
                        ""
                    };
                    if !end.is_empty() {
                        taken = end.len();
                        self.open = Some(Open {
                            end,
                            before: self.line.clone(),
                            filled: false,
                        });
                    }
                }
            }
            if c == '\n' {
                self.before = self.line.trim_end().chars().last().or(self.before);
                self.line.clear();
            } else {
                self.line.push_str(&rest[..taken]);
            }
            rest = &rest[taken..];
        }
    }

    fn hole(&mut self) -> Place {
        let place = match &self.open {
            None => Place::Elsewhere,
            Some(open) => {
                let b = open.before.trim_end();
                if !open.filled && is_path_key(b) {
                    Place::PathStart
                } else if b
                    .chars()
                    .last()
                    .or(self.before)
                    .is_some_and(|c| "=([{,:+>".contains(c))
                    || b.ends_with("return")
                {
                    Place::Value
                } else {
                    Place::Elsewhere
                }
            }
        };
        if let Some(open) = &mut self.open {
            open.filled = true;
        }
        self.line.push('\u{2026}');
        place
    }
}

/// Does the text before a quote end in the TOML key `path` and `=`? `#[path = "` is Rust's.
fn is_path_key(before: &str) -> bool {
    let Some(key) = before.strip_suffix('=').map(str::trim_end) else {
        return false;
    };
    let key = key.strip_suffix('"').unwrap_or(key);
    let Some(rest) = key.strip_suffix("path") else {
        return false;
    };
    !rest.ends_with(|c: char| c.is_alphanumeric() || c == '_' || c == '-' || c == '[')
        && !rest.trim_end().ends_with("let")
}

// ---------------------------------------------------------------------------------------------
// format strings
// ---------------------------------------------------------------------------------------------

/// One `{...}` of a format string.
struct Placeholder {
    /// The name, the index, or empty for the next one.
    arg: String,
    debug: bool,
}

/// Splits a format string into its text (`{{` read as `{`) and its placeholders.
fn split_format(s: &str) -> Vec<Result<String, Placeholder>> {
    let (mut out, mut text, mut chars) = (Vec::new(), String::new(), s.chars().peekable());
    while let Some(c) = chars.next() {
        match c {
            '{' | '}' if chars.peek() == Some(&c) => {
                chars.next();
                text.push(c);
            }
            '{' => {
                let inner: String = chars.by_ref().take_while(|c| *c != '}').collect();
                let (arg, spec) = inner.split_once(':').unwrap_or((&inner, ""));
                out.push(Ok(std::mem::take(&mut text)));
                out.push(Err(Placeholder {
                    arg: arg.trim().to_string(),
                    debug: spec.contains('?'),
                }));
            }
            c => text.push(c),
        }
    }
    out.push(Ok(text));
    out
}

/// The index of the format string among the arguments of the macro `name`, or `None` for a macro that builds no text a
/// test could write to a file.
fn format_position(name: &str) -> Option<usize> {
    match name {
        "format" | "format_args" | "formatdoc" => Some(0),
        "write" | "writeln" => Some(1),
        _ => None,
    }
}

// ---------------------------------------------------------------------------------------------
// the visitor
// ---------------------------------------------------------------------------------------------

struct Scan<'f> {
    facts: &'f Facts,
    /// Every string literal of the file.
    literals: &'f [String],
    next: Facts,
    scopes: Vec<BTreeMap<String, Value>>,
    report: Report,
}

impl<'f> Scan<'f> {
    fn new(facts: &'f Facts, literals: &'f [String]) -> Self {
        Scan {
            facts,
            literals,
            next: Facts::default(),
            scopes: vec![BTreeMap::new()],
            report: Report::default(),
        }
    }

    fn scoped<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
        self.scopes.push(BTreeMap::new());
        let r = f(self);
        self.scopes.pop();
        r
    }

    fn lookup(&self, name: &str) -> Option<&Value> {
        self.scopes
            .iter()
            .rev()
            .find_map(|s| s.get(name))
            .or_else(|| self.facts.consts.get(name))
    }

    /// Judges every hole of a finished text.
    fn check(&mut self, v: &Value) {
        if !v.iter().any(|p| matches!(p, Piece::Hole { .. })) {
            return;
        }
        self.report.templates += 1;
        let mut reader = Reader::default();
        for p in v {
            match p {
                Piece::Text(t) => reader.read(t),
                Piece::Hole { class, line, code } => {
                    let text = reader.line.trim_start().to_string();
                    let why = match (reader.hole(), class) {
                        (Place::Elsewhere, _) => None,
                        (_, Class::RawPath) => Some(Why::RawPath),
                        (Place::PathStart, Class::Untraced) => Some(Why::Untraced),
                        (_, Class::Helper) => {
                            self.report.accepted.insert(*line);
                            None
                        }
                        _ => None,
                    };
                    if let Some(why) = why {
                        self.report.sites.insert(Site {
                            line: *line,
                            why,
                            code: code.clone(),
                            text,
                        });
                    }
                }
            }
        }
    }

    fn built(&mut self, mut v: Value) -> Value {
        v.truncate(MAX_PIECES);
        self.check(&v);
        v
    }

    // --- values -----------------------------------------------------------------------------

    /// The text of an expression. Reads only; nested macros and calls are judged when the visitor reaches them.
    fn value(&mut self, e: &Expr) -> Value {
        match e {
            Expr::Lit(l) => match &l.lit {
                Lit::Str(s) => text(&s.value()),
                Lit::Char(c) => text(&c.value().to_string()),
                Lit::Int(i) => text(i.base10_digits()),
                _ => hole(Class::Untraced, e, e),
            },
            Expr::Reference(r) => self.value(&r.expr),
            Expr::Paren(p) => self.value(&p.expr),
            Expr::Group(g) => self.value(&g.expr),
            Expr::Try(t) => self.value(&t.expr),
            Expr::Unary(u) if matches!(u.op, syn::UnOp::Deref(_)) => self.value(&u.expr),
            Expr::Path(p) => {
                let name = p
                    .path
                    .segments
                    .last()
                    .map(|s| s.ident.to_string())
                    .unwrap_or_default();
                self.lookup(&name)
                    .cloned()
                    .unwrap_or_else(|| hole(Class::Untraced, e, e))
            }
            Expr::Field(f) => {
                let syn::Member::Named(name) = &f.member else {
                    return hole(Class::Untraced, e, e);
                };
                self.facts
                    .fields
                    .get(&name.to_string())
                    .cloned()
                    .unwrap_or_else(|| hole(Class::Untraced, e, e))
            }
            Expr::Binary(b) if matches!(b.op, syn::BinOp::Add(_)) => {
                let mut v = self.value(&b.left);
                v.extend(self.value(&b.right));
                v
            }
            Expr::Array(a) => self.list(a.elems.iter(), "\n"),
            Expr::Block(b) => self.block_value(&b.block),
            Expr::Unsafe(b) => self.block_value(&b.block),
            Expr::If(i) => {
                let then = self.block_value(&i.then_branch);
                let other = i.else_branch.as_ref().map(|(_, e)| self.value(e));
                worst([then].into_iter().chain(other)).unwrap()
            }
            Expr::Match(m) => {
                let arms: Vec<Value> = m.arms.iter().map(|a| self.value(&a.body)).collect();
                worst(arms).unwrap_or_else(|| hole(Class::Untraced, e, e))
            }
            Expr::Closure(c) => self.value(&c.body),
            Expr::Macro(m) => self
                .macro_value(&m.mac)
                .unwrap_or_else(|| hole(Class::Untraced, e, e)),
            Expr::Call(c) => self.call_value(e, c),
            Expr::MethodCall(m) => self.method_value(e, m),
            _ => hole(Class::Untraced, e, e),
        }
    }

    /// The texts of a list with `separator` between them. A list that is never joined reads as one text to a line.
    fn list<'e>(&mut self, elems: impl Iterator<Item = &'e Expr>, separator: &str) -> Value {
        let mut v = Vec::new();
        for (i, e) in elems.enumerate() {
            if i > 0 {
                v.push(Piece::Text(separator.to_string()));
            }
            v.extend(self.value(e));
        }
        v
    }

    /// `[a, b].concat()` and `vec![a, b].join(separator)`, where the list is written out.
    fn joined(&mut self, m: &syn::ExprMethodCall) -> Option<Value> {
        let separator = match m.method.to_string().as_str() {
            "concat" => String::new(),
            "join" => literal(&self.value(m.args.first()?))?,
            _ => return None,
        };
        match &*m.receiver {
            Expr::Array(a) => Some(self.list(a.elems.iter(), &separator)),
            Expr::Macro(v) if v.mac.path.is_ident("vec") => {
                Some(self.list(parse_args(&v.mac.tokens)?.iter(), &separator))
            }
            _ => None,
        }
    }

    fn block_value(&mut self, b: &syn::Block) -> Value {
        self.scoped(|s| {
            for stmt in &b.stmts {
                s.bind_statement(stmt);
            }
            s.tail(b)
        })
    }

    /// The value of a block whose bindings are in scope.
    fn tail(&mut self, b: &syn::Block) -> Value {
        match b.stmts.last() {
            Some(syn::Stmt::Expr(e, None)) => self.value(e),
            Some(syn::Stmt::Macro(m)) if m.semi_token.is_none() => self
                .macro_value(&m.mac)
                .unwrap_or_else(|| hole(Class::Untraced, b, "")),
            _ => hole(Class::Untraced, b, ""),
        }
    }

    fn call_value(&mut self, e: &Expr, c: &syn::ExprCall) -> Value {
        let Expr::Path(f) = &*c.func else {
            return hole(Class::Untraced, e, e);
        };
        let name = f
            .path
            .segments
            .last()
            .map(|s| s.ident.to_string())
            .unwrap_or_default();
        let first = c.args.first();
        if HELPERS.contains(&name.as_str()) {
            return hole(Class::Helper, e, e);
        }
        match (name.as_str(), first) {
            ("from" | "Some" | "Ok" | "Borrowed" | "Owned" | "to_string" | "to_owned", Some(a))
                if c.args.len() == 1 =>
            {
                self.value(a)
            }
            // `Path::display(&p)`, `Path::to_string_lossy(&p)`
            ("display" | "to_string_lossy" | "to_str", Some(_)) => hole(Class::RawPath, e, e),
            ("var" | "var_os", Some(a)) => match literal(&self.value(a)) {
                Some(v) if is_path_variable(&v) => hole(Class::RawPath, e, e),
                _ => hole(Class::Untraced, e, e),
            },
            _ => self
                .result_of(&name)
                .unwrap_or_else(|| hole(Class::Untraced, e, e)),
        }
    }

    fn result_of(&self, name: &str) -> Option<Value> {
        self.facts.results.get(name).cloned()
    }

    fn method_value(&mut self, e: &Expr, m: &syn::ExprMethodCall) -> Value {
        let name = m.method.to_string();
        if let Some(v) = self.joined(m) {
            return v;
        }
        match name.as_str() {
            // a path as text, in the OS spelling
            "display" | "to_string_lossy" | "to_str" | "into_string" | "into_os_string"
            | "as_os_str" => match class_of(&self.value(&m.receiver)) {
                Some(Class::Name) => hole(Class::Name, e, e),
                _ => hole(Class::RawPath, e, e),
            },
            "file_name" | "file_stem" | "extension" => hole(Class::Name, e, e),
            "to_string" | "to_owned" | "clone" | "as_str" | "into" | "unwrap" | "expect"
            | "into_owned" | "unwrap_or_default" | "as_ref" | "as_deref" | "borrow" | "cloned"
            | "trim" | "trim_end" | "trim_start" | "trim_end_matches" | "trim_start_matches"
            | "strip_prefix" | "strip_suffix" | "iter" | "into_iter" | "collect" | "to_vec"
            | "join" | "concat" | "and_then" | "ok" | "ok_or" | "ok_or_else" | "map_err"
            | "leak" | "into_boxed_str" | "as_mut_str" => self.value(&m.receiver),
            // `p.to_str().map(str::to_owned)` is still the path; a list mapped to texts is not followed
            "map" => match self.value(&m.receiver) {
                v if class_of(&v) == Some(Class::RawPath) => v,
                _ => hole(Class::Untraced, e, e),
            },
            "unwrap_or" | "unwrap_or_else" => {
                let (a, b) = (
                    self.value(&m.receiver),
                    m.args.first().map(|a| self.value(a)),
                );
                worst([a].into_iter().chain(b)).unwrap()
            }
            // Slashes turned by hand leave the `\\?\` prefix (as `//?/`), so the path stays raw.
            "replace" | "replacen" if m.args.len() >= 2 => {
                let receiver = self.value(&m.receiver);
                match literal(&self.value(&m.args[0])) {
                    Some(marker) if literal(&self.value(&m.args[1])).as_deref() != Some("/") => {
                        let with = self.value(&m.args[1]);
                        replace(&receiver, &marker, &with)
                    }
                    _ => receiver,
                }
            }
            _ => self
                .result_of(&name)
                .unwrap_or_else(|| hole(Class::Untraced, e, e)),
        }
    }

    fn macro_value(&mut self, m: &syn::Macro) -> Option<Value> {
        let name = m.path.segments.last()?.ident.to_string();
        let args = parse_args(&m.tokens)?;
        if let Some(at) = format_position(&name) {
            return self.format_value(m, &args, at);
        }
        match name.as_str() {
            "concat" => Some(args.iter().flat_map(|a| self.value(a)).collect()),
            "vec" => Some(self.list(args.iter(), "\n")),
            "env" | "option_env" => match literal(&self.value(args.first()?)) {
                Some(v) if is_path_variable(&v) => Some(hole(Class::RawPath, m, m)),
                _ => None,
            },
            _ => None,
        }
    }

    /// The text a `format!` builds.
    fn format_value(&mut self, m: &syn::Macro, args: &[Expr], at: usize) -> Option<Value> {
        let template = literal(&self.value(args.get(at)?))?;
        let mut named: BTreeMap<String, &Expr> = BTreeMap::new();
        let mut positional: Vec<&Expr> = Vec::new();
        for a in &args[at + 1..] {
            match a {
                Expr::Assign(x) => {
                    if let Expr::Path(p) = &*x.left {
                        named.insert(p.path.get_ident()?.to_string(), &x.right);
                    }
                    positional.push(&x.right);
                }
                a => positional.push(a),
            }
        }
        let (mut out, mut next) = (Vec::new(), 0);
        for part in split_format(&template) {
            let hole_ = match part {
                Ok(t) => {
                    out.push(Piece::Text(t));
                    continue;
                }
                Err(h) => h,
            };
            let expr = if hole_.arg.is_empty() {
                next += 1;
                positional.get(next - 1).copied()
            } else if let Ok(i) = hole_.arg.parse::<usize>() {
                positional.get(i).copied()
            } else {
                named.get(&hole_.arg).copied()
            };
            let v = match expr {
                Some(e) => self.value(e),
                None => self.lookup(&hole_.arg).cloned().unwrap_or_else(|| {
                    hole(
                        Class::Untraced,
                        m,
                        syn::parse_str::<syn::Ident>(&hole_.arg).ok(),
                    )
                }),
            };
            if hole_.debug {
                out.push(Piece::Hole {
                    class: Class::Name,
                    line: m.span().start().line,
                    code: "{:?}".to_string(),
                });
            } else {
                out.extend(v);
            }
        }
        Some(out)
    }

    // --- bindings ---------------------------------------------------------------------------

    fn bind(&mut self, name: String, v: Value) {
        self.scopes.last_mut().unwrap().insert(name, v);
    }

    /// Binds the names of a pattern: element by element for a tuple, the whole value for a name, untraced otherwise.
    fn bind_pattern(&mut self, pat: &Pat, init: Option<&Expr>) {
        match (pat, init) {
            (Pat::Type(t), _) => self.bind_pattern(&t.pat, init),
            (Pat::Reference(r), _) => self.bind_pattern(&r.pat, init),
            (Pat::Paren(p), _) => self.bind_pattern(&p.pat, init),
            (Pat::Ident(i), Some(e)) => {
                let v = self.value(e);
                self.bind(i.ident.to_string(), v);
            }
            (Pat::Tuple(t), Some(Expr::Tuple(e))) if t.elems.len() == e.elems.len() => {
                for (p, e) in t.elems.iter().zip(&e.elems) {
                    self.bind_pattern(p, Some(e));
                }
            }
            // `Some(p)`, `Ok(p)`: the value inside
            (Pat::TupleStruct(t), Some(_)) if t.elems.len() == 1 => {
                self.bind_pattern(&t.elems[0], init)
            }
            (pat, _) => {
                let mut names = Names::default();
                names.visit_pat(pat);
                for n in names.0 {
                    let v = hole(Class::Untraced, pat, syn::parse_str::<syn::Ident>(&n).ok());
                    self.bind(n, v);
                }
            }
        }
    }

    /// Binds what a statement declares or appends, without judging it.
    fn bind_statement(&mut self, s: &syn::Stmt) {
        match s {
            syn::Stmt::Local(l) => self.bind_pattern(&l.pat, l.init.as_ref().map(|i| &*i.expr)),
            syn::Stmt::Expr(e, _) => {
                self.append(e);
            }
            _ => {}
        }
    }

    /// `name.push_str(x)`, `name.push(c)` and `name += x` add to the text of `name`. The name and its new text.
    fn append(&mut self, e: &Expr) -> Option<Value> {
        let (target, added) = match e {
            Expr::MethodCall(m) if matches!(m.method.to_string().as_str(), "push_str" | "push") => {
                (&*m.receiver, m.args.first()?)
            }
            Expr::Binary(b) if matches!(b.op, syn::BinOp::AddAssign(_)) => (&*b.left, &*b.right),
            _ => return None,
        };
        let Expr::Path(p) = target else { return None };
        let name = p.path.get_ident()?.to_string();
        let added = self.value(added);
        let scope = self
            .scopes
            .iter_mut()
            .rev()
            .find(|s| s.contains_key(&name))?;
        let v = scope.get_mut(&name)?;
        v.extend(added);
        v.truncate(MAX_PIECES);
        Some(v.clone())
    }

    /// Binds the parameters of a function or closure to the worst argument any call in this file passes.
    fn bind_params<'p>(&mut self, name: &str, params: impl Iterator<Item = &'p Pat>) {
        for (i, p) in params.enumerate() {
            let known = self.facts.args.get(&(name.to_string(), i)).cloned();
            match (p, known) {
                (Pat::Ident(id), Some(v)) => self.bind(id.ident.to_string(), v),
                (Pat::Type(t), Some(v)) if matches!(&*t.pat, Pat::Ident(_)) => {
                    let Pat::Ident(id) = &*t.pat else {
                        unreachable!()
                    };
                    self.bind(id.ident.to_string(), v);
                }
                (p, _) => self.bind_pattern(p, None),
            }
        }
    }

    /// `s.replace("MARKER", raw)` where the text of `s` is not known: judged in every string literal of the file that holds the
    /// marker, because one of them is the template.
    fn replace_in_unknown(&mut self, m: &syn::ExprMethodCall) {
        let [marker, with, ..] = m.args.iter().collect::<Vec<_>>()[..] else {
            return;
        };
        let (template, with) = (self.value(&m.receiver), self.value(with));
        let Some(marker) = literal(&self.value(marker)).filter(|t| !t.is_empty()) else {
            return;
        };
        if class_of(&with) != Some(Class::RawPath) || literal(&template).is_some() {
            return;
        }
        let literals = self.literals;
        for t in literals.iter().filter(|t| t.contains(&marker)) {
            let v = replace(&text(t), &marker, &with);
            self.check(&v);
        }
    }

    fn function(&mut self, sig: &syn::Signature, block: &syn::Block) {
        let name = sig.ident.to_string();
        self.scoped(|s| {
            let params = sig.inputs.iter().filter_map(|a| {
                if let syn::FnArg::Typed(t) = a {
                    Some(&*t.pat)
                } else {
                    None
                }
            });
            s.bind_params(&name, params);
            visit::visit_block(s, block);
            let v = s.tail(block);
            keep_worst(&mut s.next.results, name, v);
        });
    }

    /// Judges the macros inside tokens that are not Rust expressions (`macro_rules!`, a macro with its own syntax).
    fn loose_tokens(&mut self, tokens: TokenStream) {
        let trees: Vec<TokenTree> = tokens.into_iter().collect();
        for (i, t) in trees.iter().enumerate() {
            let TokenTree::Group(g) = t else { continue };
            if let [TokenTree::Ident(name), TokenTree::Punct(bang)] = &trees[i.saturating_sub(2)..i]
            {
                if bang.as_char() == '!' && format_position(&name.to_string()).is_some() {
                    let call: TokenStream = [trees[i - 2].clone(), trees[i - 1].clone(), t.clone()]
                        .into_iter()
                        .collect();
                    if let Ok(m) = syn::parse2::<syn::Macro>(call) {
                        self.visit_macro(&m);
                        continue;
                    }
                }
            }
            self.loose_tokens(g.stream());
        }
    }
}

/// Every string literal in `tokens`, macro arguments included.
fn string_literals(tokens: TokenStream, out: &mut Vec<String>) {
    for t in tokens {
        match t {
            TokenTree::Group(g) => string_literals(g.stream(), out),
            TokenTree::Literal(l) => {
                if let Lit::Str(s) = Lit::new(l) {
                    out.push(s.value());
                }
            }
            _ => {}
        }
    }
}

/// The names a pattern binds.
#[derive(Default)]
struct Names(Vec<String>);

impl<'ast> Visit<'ast> for Names {
    fn visit_pat_ident(&mut self, i: &'ast syn::PatIdent) {
        self.0.push(i.ident.to_string());
        visit::visit_pat_ident(self, i);
    }
}

/// An environment variable that holds an absolute path.
fn is_path_variable(name: &str) -> bool {
    [
        "CARGO_MANIFEST_DIR",
        "CARGO_TARGET_DIR",
        "CARGO_TARGET_TMPDIR",
        "CARGO_HOME",
        "OUT_DIR",
        "HOME",
        "USERPROFILE",
        "TMPDIR",
        "TEMP",
        "TMP",
    ]
    .contains(&name)
        || name.starts_with("CARGO_BIN_EXE_")
}

/// The arguments of a macro that takes a comma separated list of expressions.
fn parse_args(tokens: &TokenStream) -> Option<Vec<Expr>> {
    use syn::parse::Parser;
    Punctuated::<Expr, syn::Token![,]>::parse_terminated
        .parse2(tokens.clone())
        .ok()
        .map(|p| p.into_iter().collect())
}

impl<'ast> Visit<'ast> for Scan<'_> {
    fn visit_item_fn(&mut self, f: &'ast syn::ItemFn) {
        let name = f.sig.ident.to_string();
        if HELPERS.contains(&name.as_str()) {
            self.report.sites.insert(Site {
                line: f.sig.ident.span().start().line,
                why: Why::SecondHelper,
                code: name,
                text: String::new(),
            });
        }
        self.function(&f.sig, &f.block);
    }

    fn visit_impl_item_fn(&mut self, f: &'ast syn::ImplItemFn) {
        self.function(&f.sig, &f.block);
    }

    fn visit_item_const(&mut self, c: &'ast syn::ItemConst) {
        visit::visit_item_const(self, c);
        let v = self.value(&c.expr);
        self.next.consts.insert(c.ident.to_string(), v);
    }

    fn visit_item_static(&mut self, c: &'ast syn::ItemStatic) {
        visit::visit_item_static(self, c);
        let v = self.value(&c.expr);
        self.next.consts.insert(c.ident.to_string(), v);
    }

    fn visit_block(&mut self, b: &'ast syn::Block) {
        self.scoped(|s| visit::visit_block(s, b));
    }

    fn visit_local(&mut self, l: &'ast syn::Local) {
        let init = l.init.as_ref().map(|i| &*i.expr);
        if let (Pat::Ident(name), Some(Expr::Closure(c))) = (&l.pat, init) {
            // a closure is called by its name, like a function
            let name = name.ident.to_string();
            self.scoped(|s| {
                s.bind_params(&name, c.inputs.iter());
                s.visit_expr(&c.body);
                let v = s.value(&c.body);
                keep_worst(&mut s.next.results, name, v);
            });
            return;
        }
        visit::visit_local(self, l);
        self.bind_pattern(&l.pat, init);
    }

    fn visit_expr_closure(&mut self, c: &'ast syn::ExprClosure) {
        self.scoped(|s| {
            for p in &c.inputs {
                s.bind_pattern(p, None);
            }
            s.visit_expr(&c.body);
        });
    }

    fn visit_expr_for_loop(&mut self, f: &'ast syn::ExprForLoop) {
        self.visit_expr(&f.expr);
        self.scoped(|s| {
            let mut list = &*f.expr;
            loop {
                list = match list {
                    Expr::Reference(r) => &r.expr,
                    Expr::MethodCall(m)
                        if matches!(m.method.to_string().as_str(), "iter" | "into_iter") =>
                    {
                        &m.receiver
                    }
                    _ => break,
                };
            }
            match list {
                Expr::Array(a) if !a.elems.is_empty() => {
                    let mut worst_of: BTreeMap<String, Value> = BTreeMap::new();
                    for e in &a.elems {
                        let bound = s.scoped(|s| {
                            s.bind_pattern(&f.pat, Some(e));
                            s.scopes.last().unwrap().clone()
                        });
                        for (n, v) in bound {
                            keep_worst(&mut worst_of, n, v);
                        }
                    }
                    s.scopes.last_mut().unwrap().extend(worst_of);
                }
                _ => s.bind_pattern(&f.pat, None),
            }
            s.visit_block(&f.body);
        });
    }

    fn visit_expr_if(&mut self, i: &'ast syn::ExprIf) {
        self.scoped(|s| {
            s.visit_expr(&i.cond); // binds the names of `if let`
            s.visit_block(&i.then_branch);
        });
        if let Some((_, e)) = &i.else_branch {
            self.visit_expr(e);
        }
    }

    fn visit_expr_let(&mut self, l: &'ast syn::ExprLet) {
        self.visit_expr(&l.expr);
        self.bind_pattern(&l.pat, Some(&l.expr));
    }

    fn visit_arm(&mut self, a: &'ast syn::Arm) {
        self.scoped(|s| {
            s.bind_pattern(&a.pat, None);
            visit::visit_arm(s, a);
        });
    }

    fn visit_expr_struct(&mut self, e: &'ast syn::ExprStruct) {
        visit::visit_expr_struct(self, e);
        for f in &e.fields {
            if let syn::Member::Named(n) = &f.member {
                let v = self.value(&f.expr);
                keep_worst(&mut self.next.fields, n.to_string(), v);
            }
        }
    }

    fn visit_expr_call(&mut self, c: &'ast syn::ExprCall) {
        visit::visit_expr_call(self, c);
        if let Expr::Path(f) = &*c.func {
            let name = f
                .path
                .segments
                .last()
                .map(|s| s.ident.to_string())
                .unwrap_or_default();
            for (i, a) in c.args.iter().enumerate() {
                let v = self.value(a);
                keep_worst(&mut self.next.args, (name.clone(), i), v);
            }
        }
    }

    fn visit_expr_method_call(&mut self, m: &'ast syn::ExprMethodCall) {
        visit::visit_expr_method_call(self, m);
        let e = Expr::MethodCall(m.clone());
        let name = m.method.to_string();
        if name == "replace" || name == "replacen" {
            let v = self.value(&e);
            self.built(v);
            self.replace_in_unknown(m);
        } else if let Some(v) = self.joined(m) {
            self.built(v);
        } else if let Some(v) = self.append(&e) {
            self.built(v);
        }
        for (i, a) in m.args.iter().enumerate() {
            let v = self.value(a);
            keep_worst(&mut self.next.args, (name.clone(), i), v);
        }
    }

    fn visit_expr_binary(&mut self, b: &'ast syn::ExprBinary) {
        visit::visit_expr_binary(self, b);
        let e = Expr::Binary(b.clone());
        if matches!(b.op, syn::BinOp::Add(_)) {
            let v = self.value(&e);
            self.built(v);
        } else if let Some(v) = self.append(&e) {
            self.built(v);
        }
    }

    fn visit_macro(&mut self, m: &'ast syn::Macro) {
        let name = m
            .path
            .segments
            .last()
            .map(|s| s.ident.to_string())
            .unwrap_or_default();
        let Some(args) = parse_args(&m.tokens) else {
            self.loose_tokens(m.tokens.clone());
            return;
        };
        if format_position(&name).is_some() || name == "concat" {
            if let Some(v) = self.macro_value(m) {
                self.built(v);
            }
        }
        // The argument expressions were parsed here, so they are visited here: `Visit` does not look inside a macro.
        for a in &args {
            Visit::visit_expr(self, a);
        }
    }
}
