//! Every `.wj` program the repository ships as tooling (`scripts/`, `tools/`, the bench drivers) must resolve every
//! `std` item it names against the CURRENT std. A pull request that removes or renames a std function changes no
//! `.wj` file of its own, so git merges it cleanly and no other test notices a script that still calls it (this
//! happened with `fs.file_name` and `scripts/wj/changelog_collect.wj`). This gate runs the front-end check of the
//! binary under test (`wj check --json FILE`, no cargo, no rustc, nothing is executed) on each program and fails on
//! the resolution errors: `WJ0002` (a function a std module does not provide) and `WJ0006` (an import or `std::`
//! path that does not resolve). Other diagnostics are not this gate's business. A program the front end cannot parse
//! (`WJ0011`, `WJ0012`, `WJ0191`), or a report that checked no file, is "the check did not run" and fails the gate:
//! its std calls were never judged.
//!
//! The ecosystem is found the way the other script tests find it (`tests/common/ecosystem.rs`): a set `WJ_ECOSYSTEM`
//! is the only candidate and must hold `packages/` (else this gate fails), unset it is `windjammer-ecosystem/` at the
//! repository root. A program needs a checkout exactly when a path dependency its nearest `wj.toml` declares does not
//! exist (paths expanded by the compiler's own expander); each such program is a loud `SKIP needs ecosystem:
//! <script>: <missing path>` line, counted in the summary line, and set `WJ_REQUIRE_TOOLCHAINS` makes it a failure.
//! When the ecosystem is found, nothing may be skipped and `scripts/wj/changelog_collect.wj` must be judged. A program that fails to resolve WITH the ecosystem present fails. The `fixture_*` tests pin
//! `WJ_ECOSYSTEM` to a path that does not exist, so they judge the same thing on every machine.
//!
//! The failure names the file, line and the unresolved item. `fixture_*` tests are the must-fail checks: a call to a
//! std function that does not exist, planted in a fresh script and in a copy of a real one, has to be reported; a
//! script that does not parse, or that sits under a copy of `scripts/wj/wj.toml` with the ecosystem missing, has to
//! be refused. The gate cannot go quiet through a filter that matches nothing.

#[path = "common/ecosystem.rs"]
mod ecosystem;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const WJ: &str = env!("CARGO_BIN_EXE_wj");

/// Directory trees whose `.wj` files are searched (relative to the repository root).
const TREES: &[&str] = &[
    "scripts",
    "tools",
    "bench/agent-dx/friction",
    "bench/effects",
    "bench/interp",
    "benchmarks",
];
/// Directories never searched, repository-relative: recorded task events, generated output, must-fail inputs.
const SKIP_DIRS: &[&str] = &[
    "bench/agent-dx/friction/events",
    "bench/interp/scaling/gen",
    "bench/interp/probes/fixtures",
];
/// Build output, skipped wherever it appears.
const SKIP_NAMES: &[&str] = &["target", ".wj-cache", ".git"];

/// Programs that cannot be resolved without something this checkout does not hold: (repository-relative path, why).
/// Keep it empty if you can. An entry needs a reason a reader can verify, and `skip_list_entries_still_exist` fails
/// when an entry names a file that is gone, so the list can only shrink by itself.
const SKIP: &[(&str, &str)] = &[];

/// Diagnostic codes that mean "this does not resolve" (std function, std path, local module or dependency item).
const STD_CODES: &[&str] = &["WJ0002", "WJ0006"];
/// Parse failures: the program never reached the std check, so nothing was judged.
const PARSE_CODES: &[&str] = &["WJ0011", "WJ0012", "WJ0191"];

/// A `wj check` is quick; this only stops a hang from stalling the suite.
const CHECK_TIMEOUT: Duration = Duration::from_secs(120);

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// The `WJ_ECOSYSTEM` value a check receives: the checkout when there is one, else a path that does not exist (so
/// a dev box with a stray checkout elsewhere judges what CI judges).
fn eco_value(eco: Option<&Path>) -> PathBuf {
    eco.map(Path::to_path_buf)
        .unwrap_or_else(|| std::env::temp_dir().join("wj-no-ecosystem-pinned-by-test"))
}

/// The declared path dependencies of the nearest `wj.toml` above `file` (below `root`) that do not exist, with
/// `${VAR}` expanded by the compiler's own expander and `WJ_ECOSYSTEM` as the child gets it. One message per
/// missing dependency; empty when the program declares nothing that is missing. This is the declaration, not text:
/// a comment that names the variable declares nothing.
fn missing_deps(root: &Path, file: &Path, eco: Option<&Path>) -> Vec<String> {
    let eco = eco_value(eco);
    let mut dir = file.parent();
    while let Some(d) = dir {
        if let Ok(t) = fs::read_to_string(d.join("wj.toml")) {
            let Ok(v) = t.parse::<toml::Value>() else {
                return Vec::new();
            };
            let Some(deps) = v.get("dependencies").and_then(|x| x.as_table()) else {
                return Vec::new();
            };
            let mut out = Vec::new();
            for (name, spec) in deps {
                let Some(raw) = spec.get("path").and_then(|x| x.as_str()) else {
                    continue;
                };
                let get = |k: &str| {
                    if k == "WJ_ECOSYSTEM" {
                        Some(eco.to_string_lossy().to_string())
                    } else {
                        std::env::var(k).ok().filter(|v| !v.is_empty())
                    }
                };
                match windjammer::package::graph::expand_path_vars_with(raw, get) {
                    Err(e) => out.push(format!("dependency `{name}`: {e}")),
                    Ok(x) => {
                        let at = if Path::new(&x).is_absolute() {
                            PathBuf::from(&x)
                        } else {
                            d.join(&x)
                        };
                        if !at.exists() {
                            out.push(format!(
                                "dependency `{name}`: `{}` does not exist (manifest path `{raw}`)",
                                at.display()
                            ));
                        }
                    }
                }
            }
            return out;
        }
        if d == root {
            break;
        }
        dir = d.parent();
    }
    Vec::new()
}

fn rel(root: &Path, p: &Path) -> String {
    p.strip_prefix(root)
        .unwrap_or(p)
        .to_string_lossy()
        .replace('\\', "/")
}

fn collect(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        if p.is_dir() {
            if !SKIP_NAMES.contains(&name.as_str()) && !SKIP_DIRS.contains(&rel(root, &p).as_str())
            {
                collect(root, &p, out);
            }
        } else if p.extension().is_some_and(|x| x == "wj") {
            out.push(p);
        }
    }
}

/// Every program under test, sorted, repository-relative.
fn programs(root: &Path) -> Vec<String> {
    let mut files = Vec::new();
    for t in TREES {
        collect(root, &root.join(t), &mut files);
    }
    let mut names: Vec<String> = files.iter().map(|f| rel(root, f)).collect();
    names.sort();
    names.dedup();
    names
}

/// Run `wj check --json FILE` from `cwd`, stdout to a file (no pipe to fill), killed after `CHECK_TIMEOUT`.
fn check_json(file: &Path, cwd: &Path, eco: Option<&Path>) -> Result<serde_json::Value, String> {
    let scratch = tempfile::TempDir::new().map_err(|e| format!("tempdir: {e}"))?;
    let out_path = scratch.path().join("out.json");
    let err_path = scratch.path().join("err.txt");
    let out = fs::File::create(&out_path).map_err(|e| format!("create: {e}"))?;
    let err = fs::File::create(&err_path).map_err(|e| format!("create: {e}"))?;
    let mut child = Command::new(WJ)
        .args(["check", "--json"])
        .arg(file)
        .current_dir(cwd)
        .env("NO_COLOR", "1")
        .env("WJ_ECOSYSTEM", eco_value(eco))
        .stdin(Stdio::null())
        .stdout(Stdio::from(out))
        .stderr(Stdio::from(err))
        .spawn()
        .map_err(|e| format!("could not start {WJ}: {e}"))?;
    let deadline = Instant::now() + CHECK_TIMEOUT;
    loop {
        match child.try_wait().map_err(|e| format!("wait: {e}"))? {
            Some(_) => break,
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "wj check timed out after {}s",
                    CHECK_TIMEOUT.as_secs()
                ));
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    }
    let stdout = fs::read_to_string(&out_path).unwrap_or_default();
    let stderr = fs::read_to_string(&err_path).unwrap_or_default();
    let start = stdout
        .find('{')
        .ok_or_else(|| format!("wj check printed no JSON report; stderr: {stderr}"))?;
    serde_json::from_str(&stdout[start..])
        .map_err(|e| format!("wj check report is not JSON ({e}); stderr: {stderr}"))
}

/// The std resolution errors of one program, as `file:line: CODE message` lines. `Err` when the check itself
/// did not run: that is a refusal to judge, never a pass.
fn std_findings(file: &Path, cwd: &Path, eco: Option<&Path>) -> Result<Vec<String>, String> {
    let report = check_json(file, cwd, eco)?;
    let diags = report["diagnostics"]
        .as_array()
        .ok_or("report has no `diagnostics` array")?;
    if report["summary"]["files_checked"].as_u64().unwrap_or(0) == 0 {
        return Err("the report checked no file (summary.files_checked is 0)".to_string());
    }
    for d in diags {
        let code = d["code"].as_str().unwrap_or("");
        if d["severity"].as_str() == Some("error") && PARSE_CODES.contains(&code) {
            let line = d["primary_span"]["line_start"].as_u64().unwrap_or(0);
            return Err(format!(
                "the program does not parse, so no std call was judged: {code} at line {line}: {}",
                d["message"].as_str().unwrap_or("")
            ));
        }
    }
    let mut found = Vec::new();
    for d in diags {
        let code = d["code"].as_str().unwrap_or("");
        if d["severity"].as_str() != Some("error") || !STD_CODES.contains(&code) {
            continue;
        }
        let at = &d["primary_span"];
        let name = at["file"]
            .as_str()
            .map(|f| rel(cwd, Path::new(f)))
            .unwrap_or_else(|| file.display().to_string());
        let line = at["line_start"].as_u64().unwrap_or(0);
        found.push(format!(
            "{name}:{line}: {code} {}",
            d["message"].as_str().unwrap_or("")
        ));
    }
    Ok(found)
}

#[test]
fn every_repo_wj_program_resolves_against_current_std() {
    let root = repo_root();
    let all = programs(&root);
    assert!(
        all.len() >= 40,
        "found only {} programs; the search is broken: {all:?}",
        all.len()
    );
    assert!(
        all.iter().any(|p| p == "scripts/wj/changelog_collect.wj"),
        "scripts/wj/changelog_collect.wj is not among the programs searched"
    );
    let eco = ecosystem::ecosystem(&root).unwrap_or_else(|e| panic!("{e}"));
    let require = std::env::var("WJ_REQUIRE_TOOLCHAINS").is_ok_and(|v| !v.is_empty() && v != "0");
    let mut failures = Vec::new();
    let mut judged = 0usize;
    let mut skipped_eco = 0usize;
    let mut judged_names: Vec<&str> = Vec::new();
    for p in &all {
        if SKIP.iter().any(|(s, _)| s == p) {
            continue;
        }
        let missing = missing_deps(&root, &root.join(p), eco.as_deref());
        if !missing.is_empty() {
            let why = missing.join("; ");
            assert!(
                !require,
                "needs ecosystem: {p}: {why} (WJ_REQUIRE_TOOLCHAINS is set)"
            );
            eprintln!("SKIP needs ecosystem: {p}: {why}");
            skipped_eco += 1;
            continue;
        }
        judged += 1;
        judged_names.push(p);
        match std_findings(&root.join(p), &root, eco.as_deref()) {
            Ok(f) => failures.extend(f.into_iter().map(|l| format!("{p}: {l}"))),
            Err(e) => failures.push(format!("{p}: the check did not run: {e}")),
        }
    }
    println!("repo .wj programs: {} found, {judged} judged, {skipped_eco} SKIPPED (needs ecosystem), {} on the SKIP list", all.len(), SKIP.len());
    assert!(
        judged + skipped_eco + SKIP.len() >= all.len(),
        "internal: programs went unjudged"
    );
    if eco.is_some() {
        assert_eq!(skipped_eco, 0, "the ecosystem is present, yet {skipped_eco} program(s) were skipped (see the SKIP lines)");
        assert!(
            judged_names.contains(&"scripts/wj/changelog_collect.wj"),
            "scripts/wj/changelog_collect.wj was not judged"
        );
    }
    assert!(
        failures.is_empty(),
        "{} repo .wj program(s) unresolved std/module items. A std change removed or renamed them: update the \
         script, or restore the item.\n  {}",
        failures.len(),
        failures.join("\n  ")
    );
}

#[test]
fn ecosystem_set_but_missing_is_an_error_not_a_fallback() {
    let root = tempfile::TempDir::new().unwrap();
    fs::create_dir_all(root.path().join("windjammer-ecosystem/packages")).unwrap();
    let r = ecosystem::ecosystem_from(Some(std::ffi::OsStr::new("/nonexistent")), root.path());
    let e = r
        .expect_err("a set WJ_ECOSYSTEM without packages/ must not fall back to the root checkout");
    assert!(e.contains("set but has no packages/"), "{e}");
    let ok = ecosystem::ecosystem_from(None, root.path()).unwrap();
    assert_eq!(ok, Some(root.path().join("windjammer-ecosystem")));
    let none = ecosystem::ecosystem_from(None, &root.path().join("empty")).unwrap();
    assert_eq!(none, None);
}

#[test]
fn fixture_manifest_that_only_mentions_the_variable_in_a_comment_is_judged() {
    let dir = tempfile::TempDir::new().unwrap();
    fs::write(dir.path().join("wj.toml"), "# no ecosystem package, so no WJ_ECOSYSTEM\n[package]\nname = \"p\"\nversion = \"0.1.0\"\nedition = \"2025\"\n").unwrap();
    let f = dir.path().join("probe.wj");
    fs::write(&f, "use std::fs\n\nfn main() {\n    let n = fs.no_such_fn_for_gate(\"x\")\n    println(\"${n}\")\n}\n").unwrap();
    assert!(
        missing_deps(dir.path(), &f, None).is_empty(),
        "a comment declares no dependency"
    );
    let found = std_findings(&f, dir.path(), None).expect("the check runs");
    assert!(
        found
            .iter()
            .any(|l| l.contains("WJ0002") && l.contains("no_such_fn_for_gate")),
        "planted call not reported: {found:?}"
    );
}

#[test]
fn scripts_results_declare_no_dependency_so_they_are_judged_without_the_ecosystem() {
    let root = repo_root();
    let results: Vec<String> = programs(&root)
        .into_iter()
        .filter(|p| p.starts_with("scripts/results/"))
        .collect();
    assert!(
        !results.is_empty(),
        "no program under scripts/results was found"
    );
    for p in &results {
        let m = missing_deps(&root, &root.join(p), None);
        assert!(m.is_empty(), "{p} would be skipped: {m:?}");
    }
    let m = missing_deps(&root, &root.join("scripts/wj/changelog_collect.wj"), None);
    assert!(
        !m.is_empty(),
        "scripts/wj declares ecosystem dependencies, which cannot exist without the ecosystem"
    );
}

#[test]
fn fixture_dependency_under_an_unset_variable_is_a_skip_not_a_failure() {
    let dir = tempfile::TempDir::new().unwrap();
    fs::write(
        dir.path().join("wj.toml"),
        "[package]\nname = \"p\"\nversion = \"0.1.0\"\nedition = \"2025\"\n[dependencies]\ndep = { path = \"${WJ_REVIEW_NO_SUCH_VAR:-./nope}/x\" }\n",
    )
    .unwrap();
    let f = dir.path().join("probe.wj");
    fs::write(&f, "fn main() {}\n").unwrap();
    let m = missing_deps(dir.path(), &f, None);
    assert_eq!(m.len(), 1, "{m:?}");
    assert!(m[0].contains("dep") && m[0].contains("nope"), "{m:?}");
}

#[test]
fn skip_list_entries_still_exist() {
    let root = repo_root();
    let all = programs(&root);
    for (path, why) in SKIP {
        assert!(
            all.iter().any(|p| p == path),
            "SKIP names {path}, which is not a searched program any more: delete the entry"
        );
        assert!(!why.trim().is_empty(), "SKIP entry {path} has no reason");
    }
}

#[test]
fn fixture_unknown_std_function_is_reported() {
    let dir = tempfile::TempDir::new().unwrap();
    let f = dir.path().join("probe.wj");
    fs::write(&f, "use std::fs\n\nfn main() {\n    let n = fs.no_such_fn_for_gate(\"x\")\n    println(\"${n}\")\n}\n").unwrap();
    let found = std_findings(&f, dir.path(), None).expect("the check runs");
    assert!(
        found
            .iter()
            .any(|l| l.contains("WJ0002") && l.contains("no_such_fn_for_gate")),
        "planted call not reported: {found:?}"
    );
}

#[test]
fn fixture_real_std_function_is_quiet() {
    let dir = tempfile::TempDir::new().unwrap();
    let f = dir.path().join("probe.wj");
    fs::write(
        &f,
        "use std::strings\n\nfn main() {\n    println(strings.trim(\"  a  \"))\n}\n",
    )
    .unwrap();
    let found = std_findings(&f, dir.path(), None).expect("the check runs");
    assert!(
        found.is_empty(),
        "a real std function was reported: {found:?}"
    );
}

#[test]
fn fixture_removed_function_in_a_copy_of_a_real_script_is_reported() {
    // what a std PR that removes a std function does to scripts/wj/changelog_collect.wj, without touching std
    let root = repo_root();
    let real = fs::read_to_string(root.join("scripts/wj/changelog_collect.wj"))
        .expect("read changelog_collect.wj");
    let target = "fs.read_to_string(";
    assert!(
        real.contains(target),
        "the mutation target is gone: pick another std call of the script"
    );
    let mutated = real.replace(target, "fs.no_such_fn_for_gate(");
    assert_ne!(mutated, real, "the mutation changed nothing");
    let dir = tempfile::TempDir::new().unwrap();
    let f = dir.path().join("changelog_collect.wj");
    fs::write(&f, mutated).unwrap();
    let found = std_findings(&f, dir.path(), None).expect("the check runs");
    assert!(
        found.iter().any(|l| l.contains("no_such_fn_for_gate")),
        "mutated real script not reported: {found:?}"
    );
    // and the unmutated copy is quiet, so the finding above is the mutation, not the copy
    fs::write(&f, &real).unwrap();
    let clean = std_findings(&f, dir.path(), None).expect("the check runs");
    assert!(clean.is_empty(), "unmutated copy reported: {clean:?}");
}

#[test]
fn fixture_script_under_the_manifest_without_the_ecosystem_is_refused_not_passed() {
    // 50 of the scripts sit under scripts/wj/wj.toml; without the ecosystem its path dependencies do not exist,
    // and `wj check` refuses the program (no report) instead of judging it: a refusal, never a pass
    let root = repo_root();
    let dir = tempfile::TempDir::new().unwrap();
    fs::copy(root.join("scripts/wj/wj.toml"), dir.path().join("wj.toml")).expect("copy wj.toml");
    let f = dir.path().join("probe.wj");
    let src = "use std::fs\nuse wj_cli_args::long_flag_value\n\nfn main() {\n    let n = fs.no_such_fn_for_gate(\"x\") ?? \"\"\n    println(\"${n}\")\n}\n";
    fs::write(&f, src).unwrap();
    let missing = missing_deps(dir.path(), &f, None);
    assert!(
        missing.len() > 1,
        "scripts/wj/wj.toml declares several ecosystem dependencies: {missing:?}"
    );
    let names: Vec<&str> = missing
        .iter()
        .map(|m| m.split('`').nth(1).expect("dependency `name`: ..."))
        .collect();
    let expected = format!(
        "wj check: {} dependencies are missing: `{}`. Set WJ_ECOSYSTEM to the checkout that provides them. \
         The manifest default is `../../windjammer-ecosystem`.\n",
        names.len(),
        names.join("`, `")
    );
    let refused = std_findings(&f, dir.path(), None).expect_err(
        "a program whose manifest dependencies are missing must be refused, not judged",
    );
    assert!(
        refused.contains("printed no JSON report") && refused.contains(&expected),
        "not the missing-ecosystem refusal; want {expected:?} in: {refused}"
    );
}

#[test]
fn fixture_program_that_does_not_parse_is_a_refusal() {
    let dir = tempfile::TempDir::new().unwrap();
    let f = dir.path().join("broken.wj");
    fs::write(
        &f,
        "use std::fs\n\nfn main( {\n    let n = fs.no_such_fn_for_gate(\"x\"\n",
    )
    .unwrap();
    let r = std_findings(&f, dir.path(), None);
    assert!(
        r.is_err(),
        "a program that does not parse was judged: {r:?}"
    );
}
