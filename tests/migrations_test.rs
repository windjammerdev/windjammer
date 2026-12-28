//! Release migration rules (`migrations/to-X.Y.Z.wj`): every rule has a golden pair
//! `tests/migrations/<id>/{before,after}.wj`, every pair has a rule, and every rule file is embedded in `wj`.
//!
//! consumes: migrations/*.wj
//! consumes: tests/migrations/*/before.wj
//! consumes: tests/migrations/*/after.wj

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use windjammer::migrations::{apply, parse_rules, parse_version, Rule, RELEASES};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// (version, rules) of every rule file on disk, oldest first.
fn rule_files() -> Vec<(String, Vec<Rule>)> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(root().join("migrations")).unwrap().flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let v = name
            .strip_prefix("to-")
            .and_then(|n| n.strip_suffix(".wj"))
            .unwrap_or_else(|| panic!("migrations/{name}: a rule file is named to-X.Y.Z.wj"));
        assert!(parse_version(v).is_some(), "migrations/{name}: `{v}` is not a release version X.Y.Z");
        let text = std::fs::read_to_string(e.path()).unwrap();
        out.push((v.to_string(), parse_rules(&format!("migrations/{name}"), &text).unwrap_or_else(|e| panic!("{e}"))));
    }
    out.sort_by_key(|(v, _)| parse_version(v));
    out
}

fn pair_dirs() -> BTreeSet<String> {
    std::fs::read_dir(root().join("tests/migrations"))
        .unwrap()
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect()
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_else(|_| panic!("{}: missing", p.display()))
}

#[test]
fn every_rule_file_is_embedded_in_wj() {
    let on_disk: Vec<String> = rule_files().into_iter().map(|(v, _)| v).collect();
    let embedded: Vec<String> = RELEASES.iter().map(|(v, _)| v.to_string()).collect();
    assert_eq!(on_disk, embedded, "migrations/ and windjammer::migrations::RELEASES (oldest first) must list the same releases");
    for (v, text) in RELEASES {
        let disk = read(&root().join(format!("migrations/to-{v}.wj")));
        assert_eq!(*text, disk, "migrations/to-{v}.wj: the embedded text is stale");
    }
}

#[test]
fn rule_ids_are_unique_across_releases() {
    let mut seen = BTreeSet::new();
    for (v, rules) in rule_files() {
        for r in rules {
            assert!(seen.insert(r.id().to_string()), "rule id `{}` (to-{v}) is used twice: it names one golden pair", r.id());
        }
    }
}

#[test]
fn every_rule_has_a_golden_pair_and_every_pair_a_rule() {
    let ids: BTreeSet<String> = rule_files().into_iter().flat_map(|(_, rs)| rs.into_iter().map(|r| r.id().to_string())).collect();
    let dirs = pair_dirs();
    let missing: Vec<&String> = ids.difference(&dirs).collect();
    let orphans: Vec<&String> = dirs.difference(&ids).collect();
    assert!(missing.is_empty(), "rules without tests/migrations/<id>/{{before,after}}.wj: {missing:?}");
    assert!(orphans.is_empty(), "tests/migrations/ directories without a rule: {orphans:?}");
}

#[test]
fn every_rule_turns_its_before_into_its_after() {
    let mut failures = Vec::new();
    for (v, rules) in rule_files() {
        for rule in &rules {
            let id = rule.id();
            let dir = root().join("tests/migrations").join(id);
            let (before, after) = (read(&dir.join("before.wj")), read(&dir.join("after.wj")));
            let one = std::slice::from_ref(rule);
            let out = apply(one, &before);
            if out.text != after {
                failures.push(format!("to-{v} `{id}`: before.wj does not become after.wj; got:\n{}", out.text));
                continue;
            }
            match rule {
                Rule::Note { .. } => {
                    if before != after || !out.notes.iter().any(|n| n.id == id) {
                        failures.push(format!("to-{v} `{id}`: a note leaves before.wj unchanged and reports it"));
                    }
                }
                _ => {
                    if out.rewrites == 0 || out.fired.iter().any(|f| f != id) {
                        failures.push(format!("to-{v} `{id}`: before.wj must exercise the rule (fired: {:?})", out.fired));
                    }
                }
            }
            if apply(one, &after).rewrites != 0 {
                failures.push(format!("to-{v} `{id}`: not idempotent on after.wj"));
            }
            // the release's other rules leave this pair alone, so the chained `wj fix --to` agrees with the pair
            if apply(&rules, &before).text != after {
                failures.push(format!("to-{v} `{id}`: the whole release does not turn before.wj into after.wj"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// `wj fix --to` on a scratch git repository: `--apply` refuses a dirty work tree unless `--allow-dirty`, writes a
/// clean one, and a dry run writes nothing.
#[test]
fn fix_to_apply_refuses_a_dirty_work_tree_unless_allowed() {
    use std::process::Command;
    let dir = std::env::temp_dir().join(format!("wj-fix-to-dirty-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let git = |args: &[&str]| {
        let ok = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(&dir)
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "git {args:?}");
    };
    let wj = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_wj")).arg("fix").args(args).current_dir(&dir).output().unwrap();
        (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
    };
    let before = "use std::test\n\n@test\nfn t() {\n    assert_gte(2, 1)\n}\n";
    let after = "use std::test\n\n@test\nfn t() {\n    assert_ge(2, 1)\n}\n";
    std::fs::write(dir.join("m.wj"), before).unwrap();
    git(&["init", "-q"]);
    git(&["add", "m.wj"]);
    git(&["commit", "-q", "-m", "init"]);
    let m = || std::fs::read_to_string(dir.join("m.wj")).unwrap();

    let (ok, out) = wj(&["--to", "0.50.0", "--from", "0.49.0", "."]);
    assert!(ok && out.contains("dry run") && out.contains("assert_gte x1"), "{out}");
    assert_eq!(m(), before, "a dry run writes nothing");

    std::fs::write(dir.join("scratch.txt"), "x").unwrap();
    let (ok, out) = wj(&["--to", "0.50.0", "--from", "0.49.0", "--apply", "."]);
    assert!(!ok && out.contains("uncommitted changes") && out.contains("--allow-dirty"), "{out}");
    assert_eq!(m(), before, "a refused --apply writes nothing");

    let (ok, out) = wj(&["--to", "0.50.0", "--from", "0.49.0", "--apply", "--allow-dirty", "."]);
    assert!(ok, "{out}");
    assert_eq!(m(), after);

    git(&["checkout", "-q", "m.wj"]);
    std::fs::remove_file(dir.join("scratch.txt")).unwrap();
    let (ok, out) = wj(&["--to", "0.50.0", "--from", "0.49.0", "--apply", "."]);
    assert!(ok, "a clean work tree is migrated: {out}");
    assert_eq!(m(), after);
    std::fs::remove_dir_all(&dir).unwrap();
}
