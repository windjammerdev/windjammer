//! The TextMate grammar (`editors/textmate/windjammer.tmLanguage.json`, scope `source.wj`), generated from the compiler's
//! own tables so it cannot drift: the keyword table (`src/lexer/keywords.rs`), the operators and punctuation (found by
//! lexing, see `gen_lang::operators`) and the numeric type names (`type_classification`). Literal and comment forms
//! (strings, raw strings, `${..}` interpolation, chars, lifetimes, radix numbers with suffixes, `//`, `///`, nested
//! `/* */`) are pinned to the lexer by the shapes in `src/lexer/`. The same text is written to the VS Code extension.
//!
//! The JSON is printed by the small ordered emitter below (not serde_json, whose key order depends on Cargo features), so
//! the bytes are a pure function of the tables.

use windjammer::lexer::keywords::{KeywordClass, KeywordInfo, KEYWORDS};
use windjammer::type_classification::{is_integer_type, is_numeric_type};

/// Where the grammar is committed: the shared copy and the VS Code extension's copy (one generator, two paths).
pub const OUTPUTS: &[&str] = &["editors/textmate/windjammer.tmLanguage.json", "vscode-extension/syntaxes/windjammer.tmLanguage.json"];

pub const SCOPE: &str = "source.wj";

enum J {
    S(String),
    A(Vec<J>),
    O(Vec<(&'static str, J)>),
}

fn s(x: &str) -> J {
    J::S(x.to_string())
}

fn emit(j: &J, indent: usize, out: &mut String) {
    let pad = |n: usize| " ".repeat(n);
    match j {
        J::S(v) => {
            out.push('"');
            for c in v.chars() {
                match c {
                    '"' => out.push_str("\\\""),
                    '\\' => out.push_str("\\\\"),
                    '\n' => out.push_str("\\n"),
                    c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
                    c => out.push(c),
                }
            }
            out.push('"');
        }
        J::A(items) if items.is_empty() => out.push_str("[]"),
        J::A(items) => {
            out.push_str("[\n");
            for (i, it) in items.iter().enumerate() {
                out.push_str(&pad(indent + 2));
                emit(it, indent + 2, out);
                out.push_str(if i + 1 < items.len() { ",\n" } else { "\n" });
            }
            out.push_str(&pad(indent));
            out.push(']');
        }
        J::O(items) if items.is_empty() => out.push_str("{}"),
        J::O(items) => {
            out.push_str("{\n");
            for (i, (k, v)) in items.iter().enumerate() {
                out.push_str(&pad(indent + 2));
                out.push_str(&format!("\"{k}\": "));
                emit(v, indent + 2, out);
                out.push_str(if i + 1 < items.len() { ",\n" } else { "\n" });
            }
            out.push_str(&pad(indent));
            out.push('}');
        }
    }
}

/// `{ "name": scope, "match": regex }`
fn rule(name: &str, regex: &str) -> J {
    J::O(vec![("name", s(name)), ("match", s(regex))])
}

fn include(what: &str) -> J {
    J::O(vec![("include", s(what))])
}

fn patterns(items: Vec<J>) -> J {
    J::O(vec![("patterns", J::A(items))])
}

/// Escape a lexeme for use in a regular expression (outside a character class).
fn escape(lexeme: &str) -> String {
    let mut out = String::new();
    for c in lexeme.chars() {
        if "\\.+*?()|[]{}^$".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// `(?:a|b|c)`, longest first so that `<<=` wins over `<<` and `<`.
fn alternation(mut words: Vec<String>, escape_each: bool) -> String {
    words.sort_by(|a, b| b.len().cmp(&a.len()).then(a.cmp(b)));
    words.dedup();
    let parts: Vec<String> = words.iter().map(|w| if escape_each { escape(w) } else { w.clone() }).collect();
    format!("(?:{})", parts.join("|"))
}

const CONTROL: &[&str] = &["await", "break", "continue", "defer", "else", "for", "if", "in", "loop", "match", "return", "while"];
const DECLARATION: &[&str] = &["const", "enum", "extern", "fn", "impl", "let", "mod", "static", "struct", "trait", "type"];
const MODIFIER: &[&str] = &["async", "dyn", "mut", "pub", "unsafe"];
const IMPORT: &[&str] = &["use"];
const SELF_WORDS: &[&str] = &["Self", "self"];
const BOOLEAN: &[&str] = &["false", "true"];

/// Numeric type names, found by asking the compiler about every `i`/`u`/`f` width (so a new width needs no edit here).
fn numeric_types() -> (Vec<String>, Vec<String>) {
    let mut ints = Vec::new();
    let mut all = Vec::new();
    for prefix in ["i", "u", "f"] {
        for width in ["8", "16", "32", "64", "128", "size"] {
            let name = format!("{prefix}{width}");
            if is_numeric_type(&name) {
                all.push(name.clone());
            }
            if is_integer_type(&name) {
                ints.push(name);
            }
        }
    }
    (ints, all)
}

/// The grammar for a keyword table and an operator list (the real ones are `KEYWORDS` and `gen_lang::operators()`).
pub fn render(keywords: &[KeywordInfo], operators: &[String]) -> String {
    let (int_types, num_types) = numeric_types();
    let int_suffix = alternation(int_types, false);
    let words = |f: &dyn Fn(&KeywordInfo) -> bool| -> Vec<String> {
        let mut w: Vec<String> = keywords.iter().filter(|k| f(k)).map(|k| k.word.to_string()).collect();
        w.sort();
        w
    };
    let word_rule = |scope: &str, w: Vec<String>| -> Option<J> {
        (!w.is_empty()).then(|| rule(scope, &format!("\\b({})\\b", w.join("|"))))
    };
    let in_list = |list: &'static [&'static str]| move |k: &KeywordInfo| k.class == KeywordClass::Keyword && list.contains(&k.word);
    let listed: Vec<&str> = [CONTROL, DECLARATION, MODIFIER, IMPORT, SELF_WORDS, BOOLEAN].concat();
    let other = |k: &KeywordInfo| k.class == KeywordClass::Keyword && !listed.contains(&k.word);

    let mut kw: Vec<J> = Vec::new();
    kw.extend(word_rule("keyword.control.wj", words(&in_list(CONTROL))));
    kw.extend(word_rule("keyword.control.import.wj", words(&in_list(IMPORT))));
    kw.extend(word_rule("storage.type.wj", words(&in_list(DECLARATION))));
    kw.extend(word_rule("storage.modifier.wj", words(&in_list(MODIFIER))));
    kw.extend(word_rule("keyword.other.wj", words(&other)));
    kw.extend(word_rule("variable.language.self.wj", words(&|k| SELF_WORDS.contains(&k.word))));
    let float_suffix = alternation(num_types.iter().filter(|n| !is_integer_type(n)).cloned().collect(), false);
    let mut primitives = words(&|k| k.class == KeywordClass::BuiltinType);
    primitives.extend(num_types);
    primitives.sort();
    primitives.dedup();
    kw.extend(word_rule("storage.type.primitive.wj", primitives));
    kw.extend(word_rule("constant.language.boolean.wj", words(&|k| k.class == KeywordClass::Literal && BOOLEAN.contains(&k.word))));
    if keywords.iter().any(|k| k.class == KeywordClass::Literal && k.word == "_") {
        kw.push(rule("constant.language.wildcard.wj", "\\b_\\b"));
    }
    // Soft keywords are identifiers outside their position: colored only where a block or a name follows.
    kw.extend(
        (!words(&|k| k.class == KeywordClass::Soft && !SELF_WORDS.contains(&k.word)).is_empty())
            .then(|| rule("keyword.other.soft.wj", &format!("(?<![.\\w])\\b({})\\b(?=\\s*[{{A-Za-z_])", words(&|k| k.class == KeywordClass::Soft && !SELF_WORDS.contains(&k.word)).join("|")))),
    );

    let delimiters: Vec<String> = operators.iter().filter(|o| o.chars().all(|c| "()[]{},;".contains(c))).cloned().collect();
    let ops: Vec<String> = operators.iter().filter(|o| !delimiters.contains(o)).cloned().collect();

    let radix = |digits: &str, prefix: &str| format!("\\b0[{prefix}][{digits}_]+{int_suffix}?\\b");
    let comments = patterns(vec![
        rule("comment.line.documentation.wj", "///(?!/).*$"),
        rule("comment.line.double-slash.wj", "//.*$"),
        include("#block-comment"),
    ]);
    let block_comment = J::O(vec![
        ("name", s("comment.block.wj")),
        ("begin", s("/\\*")),
        ("end", s("\\*/")),
        ("patterns", J::A(vec![include("#block-comment")])),
    ]);
    let strings = patterns(vec![
        J::O(vec![("name", s("string.quoted.other.raw.wj")), ("begin", s("r(#+)\"")), ("end", s("\"\\1"))]),
        J::O(vec![
            ("name", s("string.quoted.double.wj")),
            ("begin", s("\"")),
            ("end", s("\"")),
            ("patterns", J::A(vec![include("#string-escape"), include("#interpolation")])),
        ]),
        rule("string.quoted.single.wj", "'(?:[^'\\\\]|\\\\(?:u\\{[0-9a-fA-F]{1,6}\\}|.))'"),
        rule("storage.modifier.lifetime.wj", "'[A-Za-z_][A-Za-z0-9_]*\\b(?!')"),
    ]);
    let escape_rule = patterns(vec![rule("constant.character.escape.wj", "\\\\(?:u\\{[0-9a-fA-F]{1,6}\\}|.)|\\$\\$")]);
    let interpolation = J::O(vec![
        ("name", s("meta.interpolation.wj")),
        ("begin", s("\\$\\{")),
        ("end", s("\\}")),
        ("beginCaptures", J::O(vec![("0", J::O(vec![("name", s("punctuation.section.interpolation.begin.wj"))]))])),
        ("endCaptures", J::O(vec![("0", J::O(vec![("name", s("punctuation.section.interpolation.end.wj"))]))])),
        ("patterns", J::A(vec![include("#interpolation-braces"), include("$self")])),
    ]);
    let interpolation_braces = J::O(vec![("begin", s("\\{")), ("end", s("\\}")), ("patterns", J::A(vec![include("#interpolation-braces"), include("$self")]))]);
    let numbers = patterns(vec![
        rule("constant.numeric.hex.wj", &radix("0-9a-fA-F", "xX")),
        rule("constant.numeric.binary.wj", &radix("01", "bB")),
        rule("constant.numeric.octal.wj", &radix("0-7", "oO")),
        rule("constant.numeric.float.wj", &format!("\\b[0-9][0-9_]*(?:\\.[0-9][0-9_]*(?:[eE][+-]?[0-9]+)?|[eE][+-]?[0-9]+){float_suffix}?\\b")),
        rule("constant.numeric.float.wj", &format!("\\b[0-9][0-9_]*{float_suffix}\\b")),
        rule("constant.numeric.integer.wj", &format!("\\b[0-9][0-9_]*{int_suffix}?\\b")),
    ]);
    // `fn name` comes before `#keywords` (which would otherwise take `fn` alone); calls come after it, so `if (` and
    // `while (` are colored as keywords and not as calls.
    let function_declaration = patterns(vec![J::O(vec![
        ("match", s("\\b(fn)\\s+([A-Za-z_][A-Za-z0-9_]*)")),
        ("captures", J::O(vec![("1", J::O(vec![("name", s("storage.type.wj"))])), ("2", J::O(vec![("name", s("entity.name.function.wj"))]))])),
    ])]);
    let functions = patterns(vec![rule("entity.name.function.call.wj", "\\b[a-z_][A-Za-z0-9_]*(?=\\s*\\()")]);
    let mut operator_rules = vec![rule("keyword.operator.wj", &alternation(ops, true))];
    if !delimiters.is_empty() {
        operator_rules.push(rule("punctuation.wj", &alternation(delimiters, true)));
    }

    let root = J::O(vec![
        ("$schema", s("https://raw.githubusercontent.com/martinring/tmlanguage/master/tmlanguage.json")),
        ("comment", s("GENERATED FILE - DO NOT EDIT. Generator: `wj-docs gen-grammar` (tools/docs_truth/gen_grammar.rs), from the lexer tables.")),
        ("name", s("Windjammer")),
        ("scopeName", s(SCOPE)),
        ("fileTypes", J::A(vec![s("wj"), s("wji")])),
        (
            "patterns",
            J::A(["#comments", "#strings", "#numbers", "#decorators", "#function-declaration", "#keywords", "#functions", "#types", "#operators"].iter().map(|i| include(i)).collect()),
        ),
        (
            "repository",
            J::O(vec![
                ("comments", comments),
                ("block-comment", block_comment),
                ("strings", strings),
                ("string-escape", escape_rule),
                ("interpolation", interpolation),
                ("interpolation-braces", interpolation_braces),
                ("numbers", numbers),
                ("decorators", patterns(vec![rule("entity.name.function.decorator.wj", "@[A-Za-z_][A-Za-z0-9_.]*")])),
                ("function-declaration", function_declaration),
                ("functions", functions),
                ("keywords", patterns(kw)),
                ("types", patterns(vec![rule("entity.name.type.wj", "\\b[A-Z][A-Za-z0-9_]*\\b")])),
                ("operators", patterns(operator_rules)),
            ]),
        ),
    ]);
    let mut out = String::new();
    emit(&root, 0, &mut out);
    out.push('\n');
    out
}

/// Every operator and punctuation lexeme the lexer turns into one token (`gen_lang::operators`, without the Markdown ticks).
pub fn operator_lexemes() -> Vec<String> {
    super::gen_lang::operators().into_iter().map(|row| row[0].trim_matches('`').to_string()).collect()
}

/// The committed grammar: the real keyword table and the operators the lexer produces.
pub fn textmate() -> String {
    render(KEYWORDS, &operator_lexemes())
}
