//! Every `.wj` program the repository ships as tooling (`scripts/`, `tools/`, the bench drivers) must resolve every
//! `std` item it names against the CURRENT std. A pull request that removes or renames a std function changes no
//! `.wj` file of its own, so git merges it cleanly and no other test notices a script that still calls it (this
//! happened with `fs.file_name` and `scripts/wj/changelog_collect.wj`). This gate runs the front-end check of the
//! binary under test (`wj check --json FILE`, no cargo, no rustc, nothing is executed) on each program and fails on
//! the std resolution errors: `WJ0002` (a function a std module does not provide) and `WJ0006` (an import or `std::`
//! path std does not declare). Other diagnostics are not this gate's business: scripts whose `wj.toml` points at the
//! ecosystem checkout (`WJ_ECOSYSTEM`) still get their std calls judged without it, because the check leaves an
//! unresolvable package alone and judges only what it can see.
//!
//! The failure names the file, line and the unresolved std item. `fixture_*` tests are the must-fail checks: a call
//! to a std function that does not exist, planted in a fresh script and in a copy of a real one, has to be reported,
//! so the gate cannot go quiet through a filter that matches nothing.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const WJ: &str = env!("CARGO_BIN_EXE_wj");

/// Directory trees whose `.wj` files are searched (relative to the repository root).
const TREES: &[&str] = &["scripts", "tools", "bench/agent-dx/friction", "bench/interp/probes"];
/// Single files that sit in a directory which is otherwise not tooling.
const SINGLES: &[&str] = &["bench/interp/scaling/gen.wj"];
/// Directory names never searched: recorded task events, generated output, golden and must-fail inputs, build output.
const SKIP_DIRS: &[&str] = &["events", "gen", "fixtures", "golden", "target", ".wj-cache", ".git"];

/// Programs that cannot be resolved without something this checkout does not hold: (repository-relative path, why).
/// Keep it empty if you can. An entry needs a reason a reader can verify, and `skip_list_entries_still_exist` fails
/// when an entry names a file that is gone, so the list can only shrink by itself.
const SKIP: &[(&str, &str)] = &[];

/// Diagnostic codes that mean "std does not have this".
const STD_CODES: &[&str] = &["WJ0002", "WJ0006"];

/// A `wj check` is quick; this only stops a hang from stalling the suite.
const CHECK_TIMEOUT: Duration = Duration::from_secs(120);

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn rel(root: &Path, p: &Path) -> String {
    p.strip_prefix(root).unwrap_or(p).to_string_lossy().replace('\\', "/")
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        if p.is_dir() {
            if !SKIP_DIRS.contains(&name.as_str()) {
                collect(&p, out);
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
        collect(&root.join(t), &mut files);
    }
    for s in SINGLES {
        let p = root.join(s);
        if p.is_file() {
            files.push(p);
        }
    }
    let mut names: Vec<String> = files.iter().map(|f| rel(root, f)).collect();
    names.sort();
    names.dedup();
    names
}

/// Run `wj check --json FILE` from `cwd`, stdout to a file (no pipe to fill), killed after `CHECK_TIMEOUT`.
fn check_json(file: &Path, cwd: &Path) -> Result<serde_json::Value, String> {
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
                return Err(format!("wj check timed out after {}s", CHECK_TIMEOUT.as_secs()));
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    }
    let stdout = fs::read_to_string(&out_path).unwrap_or_default();
    let stderr = fs::read_to_string(&err_path).unwrap_or_default();
    let start = stdout.find('{').ok_or_else(|| format!("wj check printed no JSON report; stderr: {stderr}"))?;
    serde_json::from_str(&stdout[start..]).map_err(|e| format!("wj check report is not JSON ({e}); stderr: {stderr}"))
}

/// The std resolution errors of one program, as `file:line: CODE message` lines. `Err` when the check itself
/// did not run: that is a refusal to judge, never a pass.
fn std_findings(file: &Path, cwd: &Path) -> Result<Vec<String>, String> {
    let report = check_json(file, cwd)?;
    let diags = report["diagnostics"].as_array().ok_or("report has no `diagnostics` array")?;
    let mut found = Vec::new();
    for d in diags {
        let code = d["code"].as_str().unwrap_or("");
        if d["severity"].as_str() != Some("error") || !STD_CODES.contains(&code) {
            continue;
        }
        let at = &d["primary_span"];
        let name = at["file"].as_str().map(|f| rel(cwd, Path::new(f))).unwrap_or_else(|| file.display().to_string());
        let line = at["line_start"].as_u64().unwrap_or(0);
        found.push(format!("{name}:{line}: {code} {}", d["message"].as_str().unwrap_or("")));
    }
    Ok(found)
}

#[test]
fn every_repo_wj_program_resolves_against_current_std() {
    let root = repo_root();
    let all = programs(&root);
    assert!(all.len() >= 40, "found only {} programs; the search is broken: {all:?}", all.len());
    assert!(all.iter().any(|p| p == "scripts/wj/changelog_collect.wj"), "scripts/wj/changelog_collect.wj is not among the programs searched");
    let mut failures = Vec::new();
    let mut judged = 0usize;
    for p in &all {
        if SKIP.iter().any(|(s, _)| s == p) {
            continue;
        }
        judged += 1;
        match std_findings(&root.join(p), &root) {
            Ok(f) => failures.extend(f.into_iter().map(|l| format!("{p}: {l}"))),
            Err(e) => failures.push(format!("{p}: the check did not run: {e}")),
        }
    }
    assert!(judged + SKIP.len() >= all.len(), "internal: programs went unjudged");
    assert!(
        failures.is_empty(),
        "{} repo .wj program(s) use std items the current std does not provide. A std change removed or renamed them: update the \
         script, or restore the item.\n  {}",
        failures.len(),
        failures.join("\n  ")
    );
}

#[test]
fn skip_list_entries_still_exist() {
    let root = repo_root();
    let all = programs(&root);
    for (path, why) in SKIP {
        assert!(all.iter().any(|p| p == path), "SKIP names {path}, which is not a searched program any more: delete the entry");
        assert!(!why.trim().is_empty(), "SKIP entry {path} has no reason");
    }
}

#[test]
fn fixture_unknown_std_function_is_reported() {
    let dir = tempfile::TempDir::new().unwrap();
    let f = dir.path().join("probe.wj");
    fs::write(&f, "use std::fs\n\nfn main() {\n    let n = fs.no_such_fn_for_gate(\"x\")\n    println(\"${n}\")\n}\n").unwrap();
    let found = std_findings(&f, dir.path()).expect("the check runs");
    assert!(found.iter().any(|l| l.contains("WJ0002") && l.contains("no_such_fn_for_gate")), "planted call not reported: {found:?}");
}

#[test]
fn fixture_real_std_function_is_quiet() {
    let dir = tempfile::TempDir::new().unwrap();
    let f = dir.path().join("probe.wj");
    fs::write(&f, "use std::strings\n\nfn main() {\n    println(strings.trim(\"  a  \"))\n}\n").unwrap();
    let found = std_findings(&f, dir.path()).expect("the check runs");
    assert!(found.is_empty(), "a real std function was reported: {found:?}");
}

#[test]
fn fixture_removed_function_in_a_copy_of_a_real_script_is_reported() {
    // what a std PR that removes `fs.file_name` does to scripts/wj/changelog_collect.wj, without touching std
    let root = repo_root();
    let real = fs::read_to_string(root.join("scripts/wj/changelog_collect.wj")).expect("read changelog_collect.wj");
    assert!(real.contains("fs.file_name("), "the mutation target is gone: pick another std call of the script");
    let dir = tempfile::TempDir::new().unwrap();
    let f = dir.path().join("changelog_collect.wj");
    fs::write(&f, real.replace("fs.file_name(", "fs.no_such_fn_for_gate(")).unwrap();
    let found = std_findings(&f, dir.path()).expect("the check runs");
    assert!(found.iter().any(|l| l.contains("no_such_fn_for_gate")), "mutated real script not reported: {found:?}");
    // and the unmutated copy is quiet, so the finding above is the mutation, not the copy
    fs::write(&f, &real).unwrap();
    let clean = std_findings(&f, dir.path()).expect("the check runs");
    assert!(clean.is_empty(), "unmutated copy reported: {clean:?}");
}
