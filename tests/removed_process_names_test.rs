//! `process::run(line)`, `process::run_with_output(..)` and `process::run_in_dir(..)` left std for one spelling,
//! `process::run_with_args(program, args)`, or `process::command(program, args).cwd(dir).run()` for another directory.
//! A tool script is not compiled by the suite, so a call that comes back with a merge would only fail when somebody
//! runs the script. This test reads every tracked `.wj` and `.md` file instead. The changelog may name them.

use std::path::Path;
use std::process::Command;

/// True when `line` calls a removed name of `std::process` (`process::run(`, `process.run(`) or names `run_with_output`
/// or `run_in_dir`.
fn names_a_removed_call(line: &str) -> bool {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let calls = |name: &str| {
        line.match_indices(name)
            .any(|(at, _)| !line[..at].chars().next_back().is_some_and(is_word))
    };
    calls("process::run(") || calls("process.run(") || calls("run_with_output") || calls("run_in_dir")
}

/// True for the changelog, which records what was removed and so names it: `CHANGELOG.md` and its fragments in
/// `changelog.d/`.
fn is_changelog(file: &str) -> bool {
    file == "CHANGELOG.md" || file.starts_with("changelog.d/")
}

#[test]
fn no_tracked_script_or_doc_uses_a_removed_process_name() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    if !root.join(".git").exists() {
        return; // a source archive, not a checkout
    }
    let out = Command::new("git")
        .current_dir(root)
        .args(["ls-files", "-z", "--", "*.wj", "*.md"])
        .output()
        .expect("run git");
    assert!(out.status.success(), "git ls-files failed: {}", String::from_utf8_lossy(&out.stderr));
    let listed = String::from_utf8_lossy(&out.stdout);
    let mut read = 0;
    let mut found = Vec::new();
    for file in listed.split('\0').filter(|f| !f.is_empty() && !is_changelog(f)) {
        let Ok(text) = std::fs::read(root.join(file)) else {
            continue; // deleted in the working tree
        };
        read += 1;
        for (n, line) in String::from_utf8_lossy(&text).lines().enumerate() {
            if names_a_removed_call(line) {
                found.push(format!("{file}:{}: {}", n + 1, line.trim()));
            }
        }
    }
    assert!(read > 1000, "only {read} files read, so the list of tracked files is wrong");
    assert!(
        found.is_empty(),
        "{} use(s) of a name std::process no longer has; call process::run_with_args(program, args), with \
         (\"sh\", [\"-c\", line]) for a shell line, or process::command(program, args).cwd(dir).run() for another \
         directory, and check `status`:\n{}",
        found.len(),
        found.join("\n")
    );
}

#[test]
fn the_check_sees_each_removed_form_and_nothing_else() {
    for old in [
        "    match process::run(cmd) {",
        "let v = (process.run(cmd) ?? \"\").trim()",
        "    match std::process::run(line) {",
        "match process.run_with_output(\"sh\", [\"-c\", c]) {",
        "use std::process::run_with_output",
        "    match process::run_in_dir(dir, \"git\", args) {",
        "let out = process.run_in_dir(root, \"ls\", [])",
    ] {
        assert!(names_a_removed_call(old), "{old}");
    }
    for fine in [
        "match process::run_with_args(\"sh\", [\"-c\", line]) {",
        "process::command(\"ls\", []).cwd(dir).run()",
        "r = subprocess.run(cmd, capture_output=True)",
        "fn my_run_with_output() {",
        "fn my_run_in_dir() {",
    ] {
        assert!(!names_a_removed_call(fine), "{fine}");
    }
}

#[test]
fn the_changelog_and_its_fragments_may_name_removed_forms() {
    for file in ["CHANGELOG.md", "changelog.d/process-command-output.md"] {
        assert!(is_changelog(file), "{file}");
    }
    for file in ["docs/changelog.md", "std/process.wj", "scripts/changelog.d.wj", "crates/x/CHANGELOG.md"] {
        assert!(!is_changelog(file), "{file}");
    }
}
