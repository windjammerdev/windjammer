//! Test runner module for Windjammer test framework
//!
//! This module provides comprehensive test running infrastructure including:
//! - Test file discovery and compilation
//! - Test execution with parallel/sequential modes
//! - JSON output for CI integration
//! - Coverage report generation

use anyhow::Result;
use std::path::Path;

mod affected;
mod def_hash;
mod layout_detect;
mod options;
mod reach;
mod test_api;
mod test_discovery;
pub mod test_execution;
mod test_extraction;
mod test_harness;
mod test_reporting;
mod util;

pub mod interpreted;
pub use options::{Selection, TestRunOptions};
pub use test_execution::rewrite_test_crate_imports;
pub use util::{copy_dir_recursive, path_to_toml_string};

pub fn run_tests(
    path: Option<&Path>,
    filter: Option<&str>,
    nocapture: bool,
    parallel: bool,
    json: bool,
) -> Result<()> {
    run_tests_with_options(TestRunOptions::from_legacy(
        path, filter, nocapture, parallel, json,
    ))
}

pub fn run_tests_with_options(mut opts: TestRunOptions) -> Result<()> {
    use colored::*;
    use std::fs;
    use std::process::Command;
    use std::time::Instant;

    use test_execution::generate_test_harness;
    use test_harness::select_files;
    use test_reporting::{generate_coverage_report, parse_test_output};

    let start_time = Instant::now();
    // The project is found from the test path (nearest `wj.toml`), never from the cwd alone:
    // the same command must behave identically whichever directory it is started in.
    let project_root = layout_detect::find_project_root(opts.path.as_deref().unwrap_or(Path::new(".")))
        .or_else(|_| std::env::current_dir())?; // a missing path is reported just below
    layout_detect::apply_inferred_test_options(&project_root, &mut opts);

    // Determine test directory
    let test_dir = opts.path.as_deref().unwrap_or_else(|| Path::new("."));

    if !test_dir.exists() {
        anyhow::bail!("Test path does not exist: {:?}", test_dir);
    }

    // Discover test files
    if !opts.json {
        print_banner();
        println!("{} Discovering tests...", "→".bright_blue().bold());
    }

    let mut discovery = test_discovery::discover(test_dir)?;
    if !discovery.errors.is_empty() {
        anyhow::bail!("{}", discovery.error_summary());
    }
    let discovered = discovery.test_count();
    keep_selected(&mut discovery, &opts.selection, test_dir, opts.json)?;

    if opts.list {
        print_listing(&discovery, opts.json);
        return Ok(());
    }

    if discovered == 0 {
        return report_no_tests(test_dir, opts.allow_empty, opts.json);
    }
    if opts.selection != Selection::All && discovery.test_count() == 0 {
        return report_none_selected(&opts.selection, discovered, opts.allow_empty);
    }

    let selected = select_files(&discovery.files, opts.filter.as_deref());
    if selected.is_empty() {
        let filter = opts.filter.as_deref().unwrap_or_default();
        if opts.allow_empty {
            println!("No tests match filter {filter:?} (--allow-empty).");
            return Ok(());
        }
        anyhow::bail!(
            "filter {filter:?} matched none of the {} discovered test(s); \
             use `wj test --list` to see them, or --allow-empty",
            discovery.test_count()
        );
    }
    let test_files: Vec<&std::path::PathBuf> = selected.iter().map(|f| &f.path).collect();
    let all_tests: Vec<_> = selected.iter().flat_map(|f| f.tests.clone()).collect();

    if !opts.json {
        println!(
            "{} Found {} test file(s), {} test function(s)",
            "✓".green().bold(),
            test_files.len().to_string().bright_white().bold(),
            all_tests.len().to_string().bright_white().bold()
        );
        for file in &test_files {
            println!(
                "    {} {}",
                "•".bright_black(),
                file.display().to_string().bright_white()
            );
        }
        println!();
    }

    // packages this one links through `path = "../pkg/build"` are built first
    crate::package::path_deps::build_missing(&project_root)?;
    // what stops a build of these files stops their tests, before any code is generated
    crate::check::build_gates::stop_tests(test_files.iter().map(|f| f.as_path()))?;

    let temp_dir = std::env::temp_dir().join(format!(
        "windjammer-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    if temp_dir.exists() {
        fs::remove_dir_all(&temp_dir)?;
    }
    fs::create_dir_all(&temp_dir)?;

    // Compile test files and generate the harness crate
    if !opts.json {
        println!("{} Compiling tests...", "→".bright_blue().bold());
    }
    generate_test_harness(&temp_dir, &selected, &project_root, &opts)?;

    // Run tests
    if !opts.json {
        println!("{}", "─".repeat(50).bright_black());
        println!("{} Running tests...", "▶".bright_green().bold());
        println!("{}", "─".repeat(50).bright_black());
        println!();
    }

    // Own the verify tree for the whole cargo run (compile, unit tests, doc tests) before anything can prune it,
    // this run's own `reclaim` included: see `active::own_tree`. No lock, no cargo: an unserialized run is the
    // race the lock exists to prevent.
    let verify_tree = crate::cargo_cache::target_dir(crate::cargo_cache::TargetKind::Verify);
    let build_lock = match crate::cargo_cache::active::own_tree(&verify_tree) {
        Ok(lock) => lock,
        Err(e) => {
            let _ = fs::remove_dir_all(&temp_dir);
            anyhow::bail!("{e}; not running cargo test unserialized");
        }
    };
    let _ = crate::cargo_cache::reclaim();
    let mut cmd = Command::new("cargo");
    cmd.arg("test").current_dir(&temp_dir);
    // Ephemeral test crates share the verify tree (often identical package names).
    let _tree = crate::cargo_cache::configure_cargo_command(&mut cmd, crate::cargo_cache::TargetKind::Verify);

    // Dogfood `--use-build-dir` / project-Cargo layouts path-depend on crates whose
    // `build.rs` tip-transpiles unless SKIP_WJ_REGEN is set. Default it for Cargo
    // children so prebuilt outbound trees are not invalidated mid-test.
    if opts.use_build_dir.is_some() || opts.use_project_cargo {
        cmd.env("SKIP_WJ_REGEN", "1");
    }

    cmd.args(test_thread_args(&opts));
    // the job cap reaches every child through `WJ_PARENT_JOBS`, exported once at startup (`toolchain::jobs::init`)

    // libtest's arguments: with `--reaching` or `--affected`, the exact path of each selected test (its file may hold
    // others); otherwise the filter, which libtest matches as a substring
    let exact: Option<Vec<String>> = (opts.selection != Selection::All).then(|| {
        let tests = selected.iter().flat_map(|f| f.tests.iter().map(move |t| (f, t)));
        let tests = tests.filter(|(_, t)| test_matches(t, opts.filter.as_deref()));
        tests.map(|(f, t)| test_harness::cargo_test_path(&f.module_name, t)).collect()
    });
    let mut libtest: Vec<String> = match &exact {
        Some(names) => names.iter().cloned().chain(["--exact".to_string()]).collect(),
        None => opts.filter.iter().cloned().collect(),
    };
    if opts.nocapture {
        libtest.push("--nocapture".into());
    }
    if !libtest.is_empty() {
        cmd.arg("--").args(&libtest);
    }

    let output = cmd.output();
    drop(build_lock);
    let output = output?;
    let duration = start_time.elapsed();

    // Parse test output
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    let test_results = parse_test_output(&stdout, &stderr);

    if opts.json {
        // JSON output for tooling
        print_json_envelope(test_dir);
        println!("  \"success\": {},", output.status.success());
        println!("  \"duration_ms\": {},", duration.as_millis());
        println!("  \"test_files\": {},", test_files.len());
        println!("  \"total_tests\": {},", all_tests.len());
        println!("  \"passed\": {},", test_results.passed);
        println!("  \"failed\": {},", test_results.failed);
        println!("  \"ignored\": {},", test_results.ignored);
        println!("  \"files\": [");
        for (i, file) in test_files.iter().enumerate() {
            println!(
                "    \"{}\"{}",
                file.display(),
                if i < test_files.len() - 1 { "," } else { "" }
            );
        }
        println!("  ],");
        println!("  \"tests\": [");
        for (i, test) in all_tests.iter().enumerate() {
            // Look up the status for this test
            // The test name in cargo output is "module::test_name"
            let module_name = selected
                .iter()
                .find(|f| f.path == test.file)
                .map(|f| f.module_name.as_str())
                .unwrap_or_default();
            let full_test_name = format!("{}::{}", module_name, test.display_name());
            let status = test_results
                .individual_results
                .get(&full_test_name)
                .or_else(|| test_results.individual_results.get(&test.display_name()))
                .map(|s| s.as_str())
                .unwrap_or("unknown");

            println!(
                "    {{\"name\": \"{}\", \"file\": \"{}\", \"status\": \"{}\"}}{}",
                test.display_name(),
                test.file.display(),
                status,
                if i < all_tests.len() - 1 { "," } else { "" }
            );
        }
        println!("  ]");
        println!("}}");
    } else {
        // Pretty output for humans
        print!("{}", stdout);
        print!("{}", stderr);

        println!();
        println!("{}", "─".repeat(50).bright_black());

        print_summary(output.status.success(), &test_results, duration);

        println!();
        println!("{}", "─".repeat(50).bright_black());
        println!();

        // Check for coverage flag in environment
        if std::env::var("WINDJAMMER_COVERAGE").is_ok() {
            println!("{} Generating coverage report...", "→".bright_blue().bold());
            generate_coverage_report(&temp_dir)?;
        }
    }

    if !output.status.success() {
        anyhow::bail!("Tests failed");
    }
    if let Some(names) = &exact {
        test_reporting::check_selected_ran(names, &test_results).map_err(|e| anyhow::anyhow!(e))?;
    }

    // Clean up (unless tests need to inspect the temp tree)
    if std::env::var("WJ_TEST_KEEP_TEMP").is_ok() {
        eprintln!("WJ_TEST_KEEP_TEMP: {}", temp_dir.display());
    } else if temp_dir.exists() {
        fs::remove_dir_all(&temp_dir)?;
    }

    Ok(())
}

/// The "Windjammer Test Framework" header of the human report.
fn print_banner() {
    use colored::*;
    println!();
    println!(
        "{}",
        "╭─────────────────────────────────────────────╮".cyan()
    );
    println!(
        "{}",
        "│  🧪  Windjammer Test Framework            │"
            .cyan()
            .bold()
    );
    println!(
        "{}",
        "╰─────────────────────────────────────────────╯".cyan()
    );
    println!();
}

/// The pass/fail block of the human report.
fn print_summary(success: bool, test_results: &test_reporting::TestResults, duration: std::time::Duration) {
    use colored::*;
    if success {
        println!();
        println!(
            "{} {} All tests passed! {}",
            "✓".green().bold(),
            "🎉".bright_white(),
            "✓".green().bold()
        );
        println!();
        println!(
            "  {} {} passed",
            "✓".green(),
            test_results.passed.to_string().bright_white().bold()
        );
        if test_results.ignored > 0 {
            println!(
                "  {} {} ignored",
                "○".yellow(),
                test_results.ignored.to_string().bright_white()
            );
        }
        println!(
            "  {} Completed in {}",
            "⏱".bright_blue(),
            format!("{:.2}s", duration.as_secs_f64())
                .bright_white()
                .bold()
        );
    } else {
        println!();
        println!(
            "{} {} Tests failed {}",
            "✗".red().bold(),
            "⚠".bright_yellow(),
            "✗".red().bold()
        );
        println!();
        println!(
            "  {} {} passed",
            "✓".green(),
            test_results.passed.to_string().bright_white()
        );
        println!(
            "  {} {} failed",
            "✗".red().bold(),
            test_results.failed.to_string().bright_white().bold()
        );
        if test_results.ignored > 0 {
            println!(
                "  {} {} ignored",
                "○".yellow(),
                test_results.ignored.to_string().bright_white()
            );
        }
        println!(
            "  {} Completed in {}",
            "⏱".bright_blue(),
            format!("{:.2}s", duration.as_secs_f64()).bright_white()
        );
    }

}

/// `--list`: print discovered files and tests without compiling anything.
fn print_listing(discovery: &test_discovery::Discovery, json: bool) {
    if json {
        let files: Vec<String> = discovery
            .files
            .iter()
            .map(|f| {
                let tests: Vec<String> = f
                    .tests
                    .iter()
                    .map(|t| format!("\"{}\"", t.display_name()))
                    .collect();
                format!(
                    "{{\"file\": \"{}\", \"module\": \"{}\", \"tests\": [{}]}}",
                    f.path.display(),
                    f.module_name,
                    tests.join(", ")
                )
            })
            .collect();
        println!("{{\"files\": [{}], \"total_tests\": {}}}", files.join(", "), discovery.test_count());
        return;
    }
    for f in &discovery.files {
        println!("{} (module {})", f.path.display(), f.module_name);
        for t in &f.tests {
            println!("    {}", t.display_name());
        }
    }
    println!(
        "{} test(s) in {} file(s)",
        discovery.test_count(),
        discovery.files.len()
    );
}

/// `wj test --affected [--base REV]` runs the doctests when this is `Some(reason)`: something changed since `base`, or
/// the change set cannot be computed (see [`affected::doctests_why`]). `start` is the tested path.
pub fn affected_doctests_why(base: &str, start: &Path) -> Option<String> {
    affected::doctests_why(base, start)
}

/// Keep the tests `selection` picks, and the files that still have a test. `root` is the tested path; `json` sends
/// what `--affected` says about its choice to stderr, so stdout stays one JSON document.
fn keep_selected(
    discovery: &mut test_discovery::Discovery,
    selection: &Selection,
    root: &Path,
    json: bool,
) -> Result<()> {
    match selection {
        Selection::All => Ok(()),
        Selection::Reaching(name) => keep_reaching(discovery, name),
        Selection::Affected { base } => {
            keep_affected(discovery, base, root, json);
            Ok(())
        }
    }
}

/// `--affected [--base REV]`: keep the tests a change since `base` can affect ([`affected::select`]), and say how
/// many were kept and why each one was; when the change set cannot be mapped to definitions, keep every test and say
/// why.
fn keep_affected(discovery: &mut test_discovery::Discovery, base: &str, root: &Path, json: bool) {
    let say = |line: String| {
        if json {
            eprintln!("{line}")
        } else {
            println!("{line}")
        }
    };
    let total = discovery.test_count();
    let tests: Vec<&test_extraction::TestFunction> =
        discovery.files.iter().flat_map(|f| &f.tests).collect();
    let why = match affected::select(&tests, base, root) {
        affected::Affected::Everything(reason) => {
            say(format!(
                "--affected: running every test ({total}): {reason}"
            ));
            return;
        }
        affected::Affected::Selected(why) => why,
    };
    let kept = why.iter().filter(|w| w.is_some()).count();
    if kept == 0 {
        say(format!("--affected: 0 selected of {total} test(s): no test reaches a definition changed since {base}"));
    } else {
        say(format!(
            "--affected: {kept} of {total} test(s) selected, changed since {base}"
        ));
        for (t, w) in tests.iter().zip(&why) {
            if let Some(w) = w {
                say(format!("  {}: {w}", t.display_name()));
            }
        }
    }
    let mut why = why.into_iter();
    for file in &mut discovery.files {
        file.tests.retain(|_| why.next().flatten().is_some());
    }
    discovery.files.retain(|f| !f.tests.is_empty());
}

/// The selection kept none of the `discovered` tests. `--reaching` names a definition, so none reaching it is an error
/// unless `--allow-empty` was given; `--affected` keeping none means nothing a test reaches changed, which is a pass
/// (and was said when the tests were selected).
fn report_none_selected(selection: &Selection, discovered: usize, allow_empty: bool) -> Result<()> {
    match selection {
        Selection::Reaching(name) => report_none_reaching(name, discovered, allow_empty),
        Selection::All | Selection::Affected { .. } => Ok(()),
    }
}

/// `--reaching NAME`: keep the tests whose reach ([`reach::ReachIndex`]) holds a definition named `NAME` (its name, its
/// path, or a `::`-suffix of its path), and the files that still have a test.
fn keep_reaching(discovery: &mut test_discovery::Discovery, name: &str) -> Result<()> {
    let tests: Vec<&test_extraction::TestFunction> = discovery.files.iter().flat_map(|f| &f.tests).collect();
    let index = reach::ReachIndex::build(&tests).map_err(|e| anyhow::anyhow!("--reaching {name}: {e}"))?;
    let keep: Vec<Vec<bool>> =
        discovery.files.iter().map(|f| f.tests.iter().map(|t| index.reaches(t, name)).collect()).collect();
    for (file, keep) in discovery.files.iter_mut().zip(keep) {
        let mut keep = keep.into_iter();
        file.tests.retain(|_| keep.next().unwrap_or(true));
    }
    discovery.files.retain(|f| !f.tests.is_empty());
    Ok(())
}

/// The test is selected by `filter` (a substring of its name or display path); `None` selects every test.
fn test_matches(t: &test_extraction::TestFunction, filter: Option<&str>) -> bool {
    filter.is_none_or(|p| t.name.contains(p) || t.display_name().contains(p))
}

/// `--reaching NAME` kept none of the `discovered` tests: an error unless `--allow-empty` was given.
fn report_none_reaching(name: &str, discovered: usize, allow_empty: bool) -> Result<()> {
    if allow_empty {
        println!("No tests reach {name:?} (--allow-empty).");
        return Ok(());
    }
    anyhow::bail!(
        "none of the {discovered} discovered test(s) reaches {name:?}; use `wj test --list` to see them, or --allow-empty"
    )
}

/// Nothing to run: an error (non-zero exit) unless `--allow-empty` was given.
fn report_no_tests(dir: &Path, allow_empty: bool, json: bool) -> Result<()> {
    let message = format!(
        "no tests found under {}. Tests are `@test` functions or `test_*` functions in any .wj \
         file (top level, inline `mod`, or receiver-less `impl` functions); files named \
         `*_test.wj`/`test_*.wj` or under `tests/` are always scanned.",
        dir.display()
    );
    if allow_empty {
        if json {
            println!("{{\"files\": [], \"tests\": [], \"note\": \"no tests found\"}}");
        } else {
            println!("{message} (--allow-empty: exiting successfully)");
        }
        return Ok(());
    }
    anyhow::bail!("{message} Pass --allow-empty if an empty test set is expected.")
}

/// Opening of `wj test --json`: schema version, command and the shared-schema front-end
/// diagnostics (docs/diagnostics-schema.json) for the tested sources.
fn print_json_envelope(test_dir: &Path) {
    let diagnostics = crate::check::check_path(test_dir, &crate::check::CheckOptions::default())
        .map(|c| c.report.diagnostics)
        .unwrap_or_default();
    println!("{{");
    println!("  \"schema_version\": {},", crate::diagnostics::SCHEMA_VERSION);
    println!("  \"command\": \"test\",");
    println!(
        "  \"diagnostics\": {},",
        serde_json::to_string(&diagnostics).unwrap_or_else(|_| "[]".to_string())
    );
}

/// The `cargo test` arguments that cap how many tests run at once: `--jobs N` (or `--parallel=false`, i.e. 1).
pub fn test_thread_args(opts: &TestRunOptions) -> Vec<String> {
    let n = if opts.parallel { opts.jobs } else { Some(1) };
    match n {
        Some(n) => vec!["--".into(), "--test-threads".into(), n.to_string()],
        None => Vec::new(),
    }
}

#[cfg(test)]
mod jobs_cap_tests {
    use super::*;

    #[test]
    fn jobs_cap_reaches_cargo_test_threads() {
        let o = TestRunOptions { jobs: Some(3), ..TestRunOptions::default() };
        assert_eq!(test_thread_args(&o), ["--", "--test-threads", "3"]);
        let seq = TestRunOptions { parallel: false, jobs: Some(4), ..TestRunOptions::default() };
        assert_eq!(test_thread_args(&seq), ["--", "--test-threads", "1"]);
        assert!(test_thread_args(&TestRunOptions::default()).is_empty());
    }
}
