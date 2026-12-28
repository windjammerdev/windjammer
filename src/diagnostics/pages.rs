//! The error documentation `wj docs` writes when it is given no query: every code of [`codes::CODES`], grouped by
//! category, as Markdown or HTML. The JSON form is the `errors.json` of `wj agent-index`
//! (`wj agent-index` writes it through [`errors_json`]).

use super::codes::{self, CodeInfo};
use super::model::{Category, Severity};
use serde_json::json;

fn heading(c: Category) -> &'static str {
    match c {
        Category::Syntax => "Syntax",
        Category::NameResolution => "Names",
        Category::Type => "Types",
        Category::Ownership => "Ownership",
        Category::Mutability => "Mutability",
        Category::Module => "Modules",
        Category::Lint => "Lints",
        Category::Effects => "Effects and capabilities",
        Category::Runtime => "Run time",
        Category::Internal => "Internal",
    }
}

fn severity(s: Severity) -> &'static str {
    match s {
        Severity::Error => "error",
        Severity::Warning => "warning",
        Severity::Note => "note",
        Severity::Help => "help",
    }
}

/// Every code under its category's heading. Categories come in the order of their first code, so none can be left out.
pub fn sections() -> Vec<(&'static str, Vec<&'static CodeInfo>)> {
    let mut out: Vec<(&'static str, Vec<&'static CodeInfo>)> = Vec::new();
    for c in codes::all() {
        let h = heading(c.category);
        match out.iter_mut().find(|(name, _)| *name == h) {
            Some((_, list)) => list.push(c),
            None => out.push((h, vec![c])),
        }
    }
    out
}

/// What each page says about a code besides its title, explanation and examples: `(label, text)`.
fn facts(c: &CodeInfo) -> Vec<(&'static str, String)> {
    let mut out = vec![
        ("Severity", severity(c.severity).to_string()),
        ("Cause", c.cause.to_string()),
        ("Fix", c.fix.to_string()),
    ];
    if !c.rust_codes.is_empty() {
        out.push(("Rust codes", c.rust_codes.join(", ")));
    }
    out
}

pub fn markdown() -> String {
    let mut md =
        String::from("# Windjammer error codes\n\nEvery code `wj explain <CODE>` knows.\n\n");
    for (name, list) in sections() {
        md.push_str(&format!("## {name}\n\n"));
        for c in list {
            md.push_str(&format!(
                "### {} - {}\n\n{}\n\n",
                c.code, c.title, c.explanation
            ));
            for (label, text) in facts(c) {
                md.push_str(&format!("- **{label}:** {text}\n"));
            }
            for (label, code) in [("Wrong", c.example_bad), ("Corrected", c.example_good)] {
                // `text`: the wrong examples are no programs, nor are some corrected ones (`wj.toml` lines, shell commands);
                // tests/diagnostics_suite.rs runs the ones the front end checks
                md.push_str(&format!(
                    "\n{label}:\n\n```text\n{}\n```\n",
                    code.trim_end()
                ));
            }
            md.push('\n');
        }
    }
    md
}

/// Every code in the diagnostics registry (`registry/diagnostics/`), keyed by code (the `errors.json` artifact).
pub fn errors_json() -> serde_json::Value {
    let errors: serde_json::Map<String, serde_json::Value> = codes::all()
        .map(|c| {
            (
                c.code.to_string(),
                json!({
                    "code": c.code,
                    "title": c.title,
                    "explanation": c.explanation,
                    "causes": [c.cause],
                    "solutions": [c.fix],
                    "example": format!("// Wrong:\n{}\n\n// Correct:\n{}", c.example_bad, c.example_good),
                    "rust_codes": c.rust_codes,
                    "maturity": c.maturity_name(),
                }),
            )
        })
        .collect();
    json!(errors)
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn anchor(heading: &str) -> String {
    heading.to_lowercase().replace(' ', "-")
}

pub fn html() -> String {
    let sections = sections();
    let mut h = format!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"UTF-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1.0\">\n<title>Windjammer error codes</title>\n<style>\n{}</style>\n</head>\n<body>\n<header>\n<h1>Windjammer error codes</h1>\n<p>wj {}</p>\n</header>\n<nav>\n<ul>\n",
        include_str!("pages.css"),
        env!("CARGO_PKG_VERSION")
    );
    for (name, _) in &sections {
        h.push_str(&format!(
            "<li><a href=\"#{}\">{name}</a></li>\n",
            anchor(name)
        ));
    }
    h.push_str("</ul>\n</nav>\n<main>\n");
    for (name, list) in &sections {
        h.push_str(&format!(
            "<section id=\"{}\">\n<h2>{name}</h2>\n",
            anchor(name)
        ));
        for c in list {
            h.push_str(&format!("<article class=\"error\" id=\"{0}\">\n<h3>{0} - {1}</h3>\n<p class=\"explanation\">{2}</p>\n<ul>\n", c.code, escape(c.title), escape(c.explanation)));
            for (label, text) in facts(c) {
                h.push_str(&format!(
                    "<li><strong>{label}:</strong> {}</li>\n",
                    escape(&text)
                ));
            }
            h.push_str("</ul>\n<div class=\"code-comparison\">\n");
            for (class, label, code) in [
                ("bad-code", "Wrong", c.example_bad),
                ("good-code", "Corrected", c.example_good),
            ] {
                h.push_str(&format!("<div class=\"{class}\">\n<h6>{label}</h6>\n<pre><code>{}</code></pre>\n</div>\n", escape(code)));
            }
            h.push_str("</div>\n</article>\n");
        }
        h.push_str("</section>\n");
    }
    h.push_str("</main>\n</body>\n</html>\n");
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_page_has_every_code_once() {
        let (md, html) = (markdown(), html());
        for c in codes::all() {
            assert_eq!(
                md.matches(&format!("### {} - ", c.code)).count(),
                1,
                "{} in the Markdown page",
                c.code
            );
            assert_eq!(
                html.matches(&format!("<article class=\"error\" id=\"{}\">", c.code))
                    .count(),
                1,
                "{} in the HTML page",
                c.code
            );
        }
        assert_eq!(
            sections().iter().map(|(_, l)| l.len()).sum::<usize>(),
            codes::all().count()
        );
    }

    /// The entries hold `<`, `>` and `&` (`Vec<int>`, `&mut`): the page shows them, a browser must not read them as markup.
    #[test]
    fn the_html_page_escapes_the_entries() {
        let html = html();
        let body = html.split_once("<main>").unwrap().1;
        for tag in body
            .split('<')
            .skip(1)
            .map(|t| t.split(['>', ' ']).next().unwrap().trim_start_matches('/'))
        {
            assert!(
                [
                    "section", "h2", "article", "h3", "p", "ul", "li", "strong", "div", "h6",
                    "pre", "code", "main", "body", "html"
                ]
                .contains(&tag),
                "unescaped `<{tag}`"
            );
        }
    }

    fn assert_strictly_ascending(codes: &[&str], what: &str) {
        for pair in codes.windows(2) {
            assert!(
                pair[0] < pair[1],
                "{what}: {} comes before {}",
                pair[0],
                pair[1]
            );
        }
    }

    /// The `(section, codes)` of the Markdown page, read back from its `## ` and `### ` lines.
    fn markdown_sections(md: &str) -> Vec<(String, Vec<String>)> {
        let mut out: Vec<(String, Vec<String>)> = Vec::new();
        for line in md.lines() {
            if let Some(name) = line.strip_prefix("## ") {
                out.push((name.to_string(), Vec::new()));
            } else if let Some(rest) = line.strip_prefix("### ") {
                let code = rest.split(" - ").next().unwrap().to_string();
                out.last_mut().expect("a code under a heading").1.push(code);
            }
        }
        out
    }

    /// The `(section, codes)` of the HTML page, read back from its `<section id=...>` and `<article ... id=...>` tags.
    fn html_sections(html: &str) -> Vec<(String, Vec<String>)> {
        let mut out: Vec<(String, Vec<String>)> = Vec::new();
        for line in html.lines() {
            if let Some(rest) = line.strip_prefix("<section id=\"") {
                out.push((rest.trim_end_matches("\">").to_string(), Vec::new()));
            } else if let Some(rest) = line.strip_prefix("<article class=\"error\" id=\"") {
                let code = rest.trim_end_matches("\">").to_string();
                out.last_mut()
                    .expect("an article in a section")
                    .1
                    .push(code);
            }
        }
        out
    }

    /// The generated pages do not change between runs: nothing in them comes from hash order, a clock or a directory listing.
    #[test]
    fn the_pages_are_deterministic() {
        assert_eq!(markdown(), markdown(), "the Markdown page");
        assert_eq!(html(), html(), "the HTML page");
        let keys = || -> Vec<(&'static str, Vec<&'static str>)> {
            sections()
                .into_iter()
                .map(|(name, list)| (name, list.into_iter().map(|c| c.code).collect()))
                .collect()
        };
        assert_eq!(keys(), keys(), "the sections");
    }

    /// `codes::CODES` is the one input of every page; its order is the order of the pages (build.rs sorts the registry files).
    #[test]
    fn the_registry_is_sorted_by_code() {
        let all: Vec<&str> = codes::all().map(|c| c.code).collect();
        assert!(!all.is_empty());
        assert_strictly_ascending(&all, "codes::all()");
    }

    /// Within each category section and in the whole listing, the Markdown page lists codes in sorted order.
    #[test]
    fn the_markdown_page_lists_codes_sorted() {
        let found = markdown_sections(&markdown());
        assert_eq!(found.len(), sections().len());
        let mut listing: Vec<&str> = Vec::new();
        for (name, list) in &found {
            let list: Vec<&str> = list.iter().map(String::as_str).collect();
            assert!(!list.is_empty(), "section {name} is empty");
            assert_strictly_ascending(&list, &format!("Markdown section {name}"));
            listing.extend(list);
        }
        // every code once, and the sections hold what `sections()` says
        let mut expected: Vec<&str> = codes::all().map(|c| c.code).collect();
        listing.sort_unstable();
        expected.sort_unstable();
        assert_eq!(listing, expected);
    }

    /// Within each category section, the HTML page lists codes in sorted order, in the same sections as the Markdown page.
    #[test]
    fn the_html_page_lists_codes_sorted() {
        let found = html_sections(&html());
        assert_eq!(found.len(), sections().len());
        for (id, list) in &found {
            let list: Vec<&str> = list.iter().map(String::as_str).collect();
            assert!(!list.is_empty(), "section {id} is empty");
            assert_strictly_ascending(&list, &format!("HTML section {id}"));
        }
        let md: Vec<Vec<String>> = markdown_sections(&markdown())
            .into_iter()
            .map(|(_, l)| l)
            .collect();
        let ht: Vec<Vec<String>> = found.into_iter().map(|(_, l)| l).collect();
        assert_eq!(md, ht, "both pages hold the same codes in the same order");
    }

    /// Each section of `sections()` is sorted, and the sections come in the order of their first code.
    #[test]
    fn the_sections_are_sorted() {
        let secs = sections();
        let mut firsts: Vec<&str> = Vec::new();
        for (name, list) in &secs {
            let list: Vec<&str> = list.iter().map(|c| c.code).collect();
            assert_strictly_ascending(&list, &format!("section {name}"));
            firsts.push(list[0]);
        }
        assert_strictly_ascending(&firsts, "the first codes of the sections");
    }

    /// The JSON catalog (`errors.json`) is the same text on every run and lists its entries in sorted order.
    #[test]
    fn the_json_catalog_is_deterministic_and_sorted() {
        let first = serde_json::to_string_pretty(&errors_json()).unwrap();
        let second = serde_json::to_string_pretty(&errors_json()).unwrap();
        assert_eq!(first, second);
        let value: serde_json::Value = serde_json::from_str(&first).unwrap();
        let keys: Vec<&str> = value
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(keys.len(), codes::all().count());
        assert_strictly_ascending(&keys, "errors.json keys");
    }

    /// `Report::to_json` writes the same text every time, and lists diagnostics in the order it was given (the order
    /// the compiler found them), so a sorted input stays sorted.
    #[test]
    fn report_to_json_is_deterministic_and_keeps_order() {
        use super::super::model::{Diagnostic, Report};
        let diagnostics: Vec<Diagnostic> = codes::all()
            .take(8)
            .map(|c| Diagnostic::new(c.code, Severity::Error, "message"))
            .collect();
        let given: Vec<&str> = codes::all().take(8).map(|c| c.code).collect();
        let report = Report::new("check", diagnostics.clone());
        assert_eq!(report.to_json(), report.to_json());
        assert_eq!(
            report.to_json(),
            Report::new("check", diagnostics).to_json()
        );
        let value: serde_json::Value = serde_json::from_str(&report.to_json()).unwrap();
        let listed: Vec<&str> = value["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["code"].as_str().unwrap())
            .collect();
        assert_eq!(listed, given);
        assert_strictly_ascending(&listed, "Report::to_json diagnostics");
    }
}
