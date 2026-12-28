//! i18n truth gate (phase 0, before any translation exists).
//!
//! Layout: the translation of English `X.md` is `docs/i18n/<lang>/X.md` (BCP 47 `<lang>`, for example
//! `docs/i18n/ja/docs/book/src/getting-started/install.md`); the translation of the root `README.md` is `README.<lang>.md`.
//! Every translation carries front matter:
//!
//! ```text
//! ---
//! source: docs/book/src/getting-started/install.md
//! source_hash: <sha256 hex of the normalized English file, see `source_hash`>
//! status: draft | reviewed
//! ---
//! ```
//!
//! Rules (each has a must-fail fixture under `tests/fixtures/i18n/`, run by `tests/docs_truth_test.rs`):
//! * fences: the code fences of a translation are byte-identical to the English ones, in order (info string and body);
//! * staleness: `source_hash` equals the hash of the English file as it is now;
//! * glossary: every keyword / std name the English prose puts in an inline code span is still there, untranslated;
//! * English-only: generated reference pages (listed in `genfiles`, carrying the generated header, under `docs/reference/`,
//!   or marked `i18n: english-only` in their front matter) are refused translations.
//!
//! The glossary is generated from `src/lexer/keywords.rs` and `src/stdlib_surface/std_functions_table.rs`
//! (`wj-docs i18n-glossary` prints it); nothing here is hand-written.

use super::{genfiles, md, regions, util, Ctx, Finding};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use windjammer::lexer::keywords::KEYWORDS;
use windjammer::stdlib_surface::std_functions::STD_FUNCTIONS;

pub const CHECK: &str = "i18n";
pub const ROOT: &str = "docs/i18n/";

/// Language tag and English source path of a translation file, from its path alone; `None` when the path is no translation.
pub fn map_path(file: &str) -> Option<(String, String)> {
    if let Some(rest) = file.strip_prefix(ROOT) {
        let (lang, src) = rest.split_once('/')?;
        return (!lang.is_empty() && src.ends_with(".md")).then(|| (lang.to_string(), src.to_string()));
    }
    let lang = file.strip_prefix("README.")?.strip_suffix(".md")?;
    (!lang.is_empty() && !lang.contains('.')).then(|| (lang.to_string(), "README.md".to_string()))
}

/// sha256 (hex) of an English file's normalized content: CRLF as LF, trailing whitespace stripped per line,
/// `wj:gen` regions (regenerated English by the generators) removed, exactly one final newline.
pub fn source_hash(text: &str) -> String {
    let mut norm = String::new();
    let mut in_region = false;
    for l in text.replace("\r\n", "\n").lines() {
        let t = l.trim();
        if t.starts_with(regions::BEGIN.trim_end()) {
            in_region = true;
            continue;
        }
        if in_region {
            if t.starts_with("<!-- wj:end") {
                in_region = false;
            }
            continue;
        }
        norm.push_str(l.trim_end());
        norm.push('\n');
    }
    let norm = format!("{}\n", norm.trim_end_matches('\n'));
    Sha256::digest(norm.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// Front matter `key: value` pairs (a leading `---` block); empty when there is none.
pub fn front_matter(text: &str) -> Vec<(String, String)> {
    let mut lines = text.lines();
    let mut out = Vec::new();
    if lines.next().map(str::trim) != Some("---") {
        return out;
    }
    for l in lines {
        if l.trim() == "---" {
            break;
        }
        if let Some((k, v)) = l.split_once(':') {
            out.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    out
}

fn get<'a>(fm: &'a [(String, String)], key: &str) -> Option<&'a str> {
    fm.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

/// Terms that stay untranslated, generated from the compiler's own tables: every lexer keyword, every std module
/// name, every `module::function`.
pub fn glossary() -> BTreeSet<String> {
    let mut g: BTreeSet<String> = KEYWORDS.iter().map(|k| k.word.to_string()).collect();
    for (m, fs) in STD_FUNCTIONS {
        g.insert(m.to_string());
        for f in *fs {
            g.insert(format!("{m}::{f}"));
        }
    }
    g
}

/// Bare function names of the std table (matched only in call form, `name()`, because words like `get` are common).
fn std_fn_names() -> BTreeSet<&'static str> {
    STD_FUNCTIONS.iter().flat_map(|(_, fs)| fs.iter().copied()).collect()
}

/// The glossary term an inline code span stands for, if any (`strings::trim`, `strings.trim`, `trim()`, `fn`).
pub fn glossary_span(span: &str, g: &BTreeSet<String>, fns: &BTreeSet<&str>) -> Option<String> {
    let s = span.trim();
    if g.contains(s) {
        return Some(s.to_string());
    }
    let dotted = s.replace('.', "::");
    let dotted = dotted.trim_end_matches("()");
    if g.contains(dotted) && dotted.contains("::") {
        return Some(dotted.to_string());
    }
    let call = s.strip_suffix("()")?;
    fns.contains(call).then(|| format!("{call}()"))
}

fn glossary_spans(text: &str, g: &BTreeSet<String>, fns: &BTreeSet<&str>) -> Vec<String> {
    let mut v: Vec<String> = md::prose_lines(text).into_iter().flat_map(|(_, l)| md::code_spans(l)).filter_map(|s| glossary_span(&s, g, fns)).collect();
    v.sort();
    v
}

/// English-only: a generated page, or one that says so.
pub fn english_only(src: &str, src_text: &str) -> Option<&'static str> {
    if genfiles::COMMITTED.iter().chain(genfiles::PUBLISHED).any(|(p, _)| *p == src) {
        return Some("a generated page (registered in genfiles)");
    }
    if src_text.contains(genfiles::HEADER_MARK) {
        return Some("a generated page (carries the GENERATED header)");
    }
    if src.starts_with("docs/reference/") {
        return Some("generated reference documentation (docs/reference/)");
    }
    if get(&front_matter(src_text), "i18n") == Some("english-only") {
        return Some("marked `i18n: english-only`");
    }
    None
}

/// All rules for one translation `file` against its English source (read through `read`; `None` = missing).
pub fn check_doc(file: &str, text: &str, read: &dyn Fn(&str) -> Option<String>) -> Vec<Finding> {
    let Some((lang, src)) = map_path(file) else { return vec![] };
    let f = |line: usize, msg: String| Finding::fail(CHECK, file, line, msg);
    let fm = front_matter(text);
    let Some(src_text) = read(&src) else {
        return vec![f(1, format!("orphan translation: its English source `{src}` does not exist"))];
    };
    if let Some(why) = english_only(&src, &src_text) {
        return vec![f(1, format!("`{src}` is English-only ({why}); delete this {lang} translation"))];
    }
    let mut out = Vec::new();
    match get(&fm, "source") {
        None => out.push(f(1, "front matter lacks `source` (the English file this translates)".into())),
        Some(s) if s != src => out.push(f(1, format!("front matter `source: {s}` disagrees with the path, which translates `{src}`"))),
        _ => {}
    }
    match get(&fm, "source_hash") {
        None => out.push(f(1, "front matter lacks `source_hash`; record the sha256 printed by `wj-docs i18n-hash <english file>`".into())),
        Some(h) if h != source_hash(&src_text) => out.push(f(1, format!("stale: `{src}` changed since this translation was made (source_hash {h} != {}); re-translate, then update `source_hash`", source_hash(&src_text)))),
        _ => {}
    }
    match get(&fm, "status") {
        Some("draft" | "reviewed") => {}
        other => out.push(f(1, format!("front matter `status` must be `draft` or `reviewed` (found {other:?})"))),
    }
    // Code fences: same count, same order, byte-identical (info string and body).
    let (ef, tf) = (md::fences(&src_text), md::fences(text));
    if ef.len() != tf.len() {
        out.push(f(1, format!("code fences: {} in the translation but {} in `{src}` (every fence is kept, in order)", tf.len(), ef.len())));
    }
    for (i, (e, t)) in ef.iter().zip(tf.iter()).enumerate() {
        if e.info != t.info || e.body != t.body {
            out.push(f(t.line, format!("code fence #{} differs from the English fence at {src}:{} (fences must be byte-identical, comments included)", i + 1, e.line)));
        }
    }
    // Glossary: every keyword/std term the English puts in code is still in code, untranslated.
    let (g, fns) = (glossary(), std_fn_names());
    let mut have = glossary_spans(text, &g, &fns);
    for term in glossary_spans(&src_text, &g, &fns) {
        match have.iter().position(|h| *h == term) {
            Some(p) => {
                have.remove(p);
            }
            None => out.push(f(1, format!("glossary term `{term}` appears in `{src}` but not (untranslated, in an inline code span) here"))),
        }
    }
    out
}

/// Translation files of the repository: `docs/i18n/**/*.md` and root `README.<lang>.md`.
pub fn translations(ctx: &Ctx) -> Vec<String> {
    util::walk(&ctx.root).into_iter().filter(|f| map_path(f).is_some()).collect()
}

pub fn check_all(ctx: &Ctx, cfg: &super::config::Config) -> Vec<Finding> {
    let read = |p: &str| std::fs::read_to_string(ctx.root.join(p)).ok();
    let mut out = Vec::new();
    for file in translations(ctx) {
        if cfg.excluded(CHECK, &file) {
            continue;
        }
        out.extend(check_doc(&file, &ctx.read(&file), &read));
    }
    out
}

/// The generated glossary as text (`wj-docs i18n-glossary`).
pub fn render_glossary() -> String {
    let mut s = String::from("# Terms that stay untranslated (generated: wj-docs i18n-glossary)\n");
    s.extend(glossary().into_iter().map(|t| format!("{t}\n")));
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paths_map_to_sources() {
        assert_eq!(map_path("docs/i18n/ja/docs/a.md"), Some(("ja".into(), "docs/a.md".into())));
        assert_eq!(map_path("README.zh-Hans.md"), Some(("zh-Hans".into(), "README.md".into())));
        assert_eq!(map_path("README.md"), None);
        assert_eq!(map_path("docs/a.md"), None);
    }
    #[test]
    fn hash_ignores_trailing_space_and_generated_regions() {
        let a = source_hash("# T  \r\n<!-- wj:gen name=x -->\nold\n<!-- wj:end -->\nbody\n\n");
        let b = source_hash("# T\n<!-- wj:gen name=x -->\nnew\n<!-- wj:end -->\nbody\n");
        assert_eq!(a, b);
        assert_ne!(a, source_hash("# T\nbody2\n"));
    }
    #[test]
    fn glossary_comes_from_the_tables() {
        let g = glossary();
        assert!(g.contains("fn") && g.contains("strings::trim") && g.contains("strings"));
        let fns = std_fn_names();
        assert_eq!(glossary_span("strings.trim()", &g, &fns).as_deref(), Some("strings::trim"));
        assert_eq!(glossary_span("hello", &g, &fns), None);
    }
}
