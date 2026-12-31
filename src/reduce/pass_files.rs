//! File-level passes: comment stripping and dropping whole files (together with the `use`
//! declarations that import them).

use super::ddmin::ddmin;
use super::project::Project;
use super::session::Session;
use super::toks::{groups, render, scan, units, without_ranges};
use crate::formatter::TokKind;

pub fn strip_comments(s: &mut Session) -> bool {
    let strip = |text: &str| -> Option<String> {
        let toks = scan(text)?;
        if !toks.iter().any(|t| t.kind == TokKind::Comment) {
            return None;
        }
        let kept: Vec<_> = toks
            .into_iter()
            .filter(|t| t.kind != TokKind::Comment)
            .collect();
        Some(render(&kept))
    };
    let mut all = s.project.clone();
    let mut any = false;
    for (k, v) in s.project.files.iter() {
        if let Some(t) = strip(v) {
            all.files.insert(k.clone(), t);
            any = true;
        }
    }
    if !any {
        return false;
    }
    if s.adopt_first(vec![all]).is_some() {
        return true;
    }
    let mut changed = false;
    for file in s.file_order() {
        if let Some(t) = s.project.files.get(&file).and_then(|v| strip(v)) {
            let c = s.project.with_file(&file, t);
            changed |= s.adopt_first(vec![c]).is_some();
        }
    }
    changed
}

/// Module name a file defines: its stem, or the directory name for `mod.wj`.
fn module_stem(rel: &str) -> String {
    let p = std::path::Path::new(rel);
    let stem = p.file_stem().and_then(|x| x.to_str()).unwrap_or("");
    if stem == "mod" {
        p.parent()
            .and_then(|d| d.file_name())
            .and_then(|x| x.to_str())
            .unwrap_or("")
            .to_string()
    } else {
        stem.to_string()
    }
}

/// `p` without `drop`, and without top-level `use`/`mod` units elsewhere that mention a dropped module.
fn drop_with_imports(p: &Project, drop: &[String]) -> Project {
    let stems: Vec<String> = drop
        .iter()
        .map(|d| module_stem(d))
        .filter(|x| !x.is_empty())
        .collect();
    let mut out = p.clone();
    for d in drop {
        out.files.remove(d);
    }
    for (k, v) in p.files.iter().filter(|(k, _)| !drop.contains(k)) {
        let Some(toks) = scan(v) else { continue };
        let root = groups(&toks).into_iter().next().expect("root group");
        let dead: Vec<_> = units(&toks, &root)
            .into_iter()
            .filter(|u| {
                matches!(toks[u.start].text.as_str(), "use" | "mod" | "pub")
                    && toks[u.clone()]
                        .iter()
                        .any(|t| t.kind == TokKind::Word && stems.contains(&t.text))
                    && toks[u.clone()]
                        .iter()
                        .any(|t| matches!(t.text.as_str(), "use" | "mod"))
            })
            .collect();
        if !dead.is_empty() {
            out.files
                .insert(k.clone(), render(&without_ranges(&toks, &dead)));
        }
    }
    out
}

/// `names` reordered so that a file comes before every file whose module it mentions, keeping the
/// given order among files that do not depend on each other (and for files in an import cycle).
///
/// Dropping a module that a surviving file still calls leaves an invalid candidate, so in import
/// order the files ddmin can drop together sit next to each other: in a chain of modules each
/// calling the one before it, the importers at the top come off in a few large chunks instead
/// of one at a time.
fn importers_first(p: &Project, names: Vec<String>) -> Vec<String> {
    let stems: Vec<String> = names.iter().map(|n| module_stem(n)).collect();
    let deps: Vec<Vec<usize>> = names
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let toks = scan(&p.files[n]).unwrap_or_default();
            let words: std::collections::HashSet<&str> = toks
                .iter()
                .filter(|t| t.kind == TokKind::Word)
                .map(|t| t.text.as_str())
                .collect();
            (0..names.len())
                .filter(|&j| j != i && !stems[j].is_empty() && words.contains(stems[j].as_str()))
                .collect()
        })
        .collect();
    let mut importers = vec![0usize; names.len()];
    for d in deps.iter().flatten() {
        importers[*d] += 1;
    }
    let mut done = vec![false; names.len()];
    let mut order = Vec::with_capacity(names.len());
    while order.len() < names.len() {
        // the first file in the given order that nothing left imports, else (a cycle) the first left
        let next = (0..names.len())
            .find(|&i| !done[i] && importers[i] == 0)
            .or_else(|| (0..names.len()).find(|&i| !done[i]))
            .expect("a file is left");
        done[next] = true;
        for &d in &deps[next] {
            importers[d] -= 1;
        }
        order.push(names[next].clone());
    }
    order
}

/// Whether a file of `p` still reaches into a dropped module through a path `stem::…` (not one
/// nested in another path, such as `std::fs::…`). The candidate cannot check clean then, so it is
/// skipped without running the check: in a chain of modules each calling the one before it, that
/// is nearly every way of splitting the chain.
fn still_reached(p: &Project, drop: &[String]) -> bool {
    let stems: Vec<String> = drop
        .iter()
        .map(|d| module_stem(d))
        // a module of the same name that survives elsewhere may be what the path reaches
        .filter(|x| !x.is_empty() && !p.files.keys().any(|k| module_stem(k) == *x))
        .collect();
    p.files.values().any(|v| {
        let Some(toks) = scan(v) else { return false };
        toks.iter().enumerate().any(|(i, t)| {
            t.kind == TokKind::Word
                && stems.contains(&t.text)
                && toks.get(i + 1).is_some_and(|n| n.text == "::")
                && (i == 0 || toks[i - 1].text != "::")
        })
    })
}

pub fn drop_files(s: &mut Session) -> bool {
    let by_size = s.file_order();
    let names = importers_first(&s.project, by_size);
    if names.len() < 2 {
        return false;
    }
    let before = s.project.files.len();
    let build = |p: &Project, removed: &[usize]| {
        let drop: Vec<String> = removed.iter().map(|&i| names[i].clone()).collect();
        let q = drop_with_imports(p, &drop);
        (!still_reached(&q, &drop)).then_some(q)
    };
    ddmin(s, names.len(), &build);
    s.project.files.len() != before
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dropping_a_module_removes_its_imports() {
        let mut p = Project::default();
        p.files
            .insert("main.wj".into(), "use util\nfn main() {\n}\n".into());
        p.files.insert("util.wj".into(), "pub fn f() {\n}\n".into());
        let q = drop_with_imports(&p, &["util.wj".to_string()]);
        assert_eq!(q.files.len(), 1);
        assert!(!q.files["main.wj"].contains("util"));
        assert!(q.files["main.wj"].contains("fn main"));
    }

    fn chain(n: usize) -> Project {
        let mut p = Project::default();
        for i in 0..n {
            let body = if i == 0 {
                "pub fn f() -> int {\n    1\n}\n".to_string()
            } else {
                format!(
                    "use m{0}\n\npub fn f() -> int {{\n    m{0}::f()\n}}\n",
                    i - 1
                )
            };
            p.files.insert(format!("m{i}.wj"), body);
        }
        p
    }

    #[test]
    fn importers_come_before_the_modules_they_import() {
        let p = chain(4);
        let given = ["m0.wj", "m2.wj", "m1.wj", "m3.wj"]
            .map(String::from)
            .to_vec();
        assert_eq!(
            importers_first(&p, given),
            ["m3.wj", "m2.wj", "m1.wj", "m0.wj"]
        );
    }

    #[test]
    fn unrelated_files_keep_their_order_and_cycles_do_not_stall() {
        let mut p = Project::default();
        p.files
            .insert("a.wj".into(), "use b\nfn x() {\n    b::y()\n}\n".into());
        p.files
            .insert("b.wj".into(), "use a\npub fn y() {\n    a::x()\n}\n".into());
        p.files.insert("c.wj".into(), "pub fn z() {\n}\n".into());
        let given = ["c.wj", "b.wj", "a.wj"].map(String::from).to_vec();
        assert_eq!(importers_first(&p, given), ["c.wj", "b.wj", "a.wj"]);
    }

    #[test]
    fn a_surviving_path_into_a_dropped_module_is_seen() {
        let p = chain(3);
        let drop = ["m1.wj".to_string()];
        assert!(still_reached(&drop_with_imports(&p, &drop), &drop));
        let top = ["m2.wj".to_string()];
        assert!(!still_reached(&drop_with_imports(&p, &top), &top));
    }

    #[test]
    fn a_module_of_the_same_name_that_survives_is_not_a_reach() {
        let mut p = chain(2);
        p.files
            .insert("a/m0.wj".into(), "pub fn f() -> int {\n    2\n}\n".into());
        let drop = ["m0.wj".to_string()];
        assert!(!still_reached(&drop_with_imports(&p, &drop), &drop));
    }

    #[test]
    fn a_nested_path_with_the_same_name_is_not_a_reach() {
        let mut p = Project::default();
        p.files.insert(
            "main.wj".into(),
            "fn main() {\n    std::fs::write(\"a\", \"b\")\n}\n".into(),
        );
        assert!(!still_reached(&p, &["fs.wj".to_string()]));
    }

    #[test]
    fn module_stem_uses_directory_for_mod_files() {
        assert_eq!(module_stem("a/b.wj"), "b");
        assert_eq!(module_stem("a/mod.wj"), "a");
    }
}
