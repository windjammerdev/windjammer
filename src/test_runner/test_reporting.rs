//! Parsing `cargo test` output and optional coverage reporting.

use anyhow::Result;
use colored::*;
use std::collections::HashMap;
use std::path::Path;
use std::process::Command;

use super::util::copy_dir_recursive;

#[derive(Default)]
pub(crate) struct TestResults {
    pub(crate) passed: usize,
    pub(crate) failed: usize,
    pub(crate) ignored: usize,
    pub(crate) individual_results: HashMap<String, String>, // test_name -> status
}

/// With `--reaching` or `--affected`, libtest runs each selected test by its exact path
/// ([`super::test_harness::cargo_test_path`]). A path that names no test matches nothing and libtest still exits 0, so
/// the run checks that libtest reported (passed, failed or ignored) as many tests as were selected, and names the
/// selected paths it did not report.
pub(crate) fn check_selected_ran(selected: &[String], results: &TestResults) -> Result<(), String> {
    let ran = results.passed + results.failed + results.ignored;
    if ran == selected.len() {
        return Ok(());
    }
    let missing: Vec<&str> = selected
        .iter()
        .filter(|p| !results.individual_results.contains_key(p.as_str()))
        .map(String::as_str)
        .collect();
    Err(format!(
        "the selection holds {} test(s) but libtest ran {ran}; not run: {}",
        selected.len(),
        if missing.is_empty() {
            "(none named in the output)".to_string()
        } else {
            missing.join(", ")
        }
    ))
}

pub(crate) fn parse_test_output(stdout: &str, _stderr: &str) -> TestResults {
    let mut results = TestResults::default();

    // Parse individual test results
    for line in stdout.lines() {
        let line = line.trim();

        // Parse individual test lines: "test module::test_name ... ok"
        if line.starts_with("test ")
            && (line.contains(" ... ok")
                || line.contains(" ... FAILED")
                || line.contains(" ... ignored"))
        {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 4 && parts[0] == "test" {
                let test_name = parts[1].to_string();
                let status = if line.contains(" ... ok") {
                    "passed"
                } else if line.contains(" ... FAILED") {
                    "failed"
                } else if line.contains(" ... ignored") {
                    "ignored"
                } else {
                    "unknown"
                };
                results
                    .individual_results
                    .insert(test_name, status.to_string());
            }
        }

        // Parse summary line for aggregate counts
        if line.contains("test result:") {
            // Example: "test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out"
            let parts: Vec<&str> = line.split_whitespace().collect();
            for (i, part) in parts.iter().enumerate() {
                if part == &"passed;" && i > 0 {
                    if let Ok(n) = parts[i - 1].parse::<usize>() {
                        results.passed += n; // Sum instead of replace
                    }
                }
                if part == &"failed;" && i > 0 {
                    if let Ok(n) = parts[i - 1].parse::<usize>() {
                        results.failed += n; // Sum instead of replace
                    }
                }
                if part == &"ignored;" && i > 0 {
                    if let Ok(n) = parts[i - 1].parse::<usize>() {
                        results.ignored += n; // Sum instead of replace
                    }
                }
            }
        }
    }

    results
}

/// Generate coverage report using cargo-llvm-cov
pub(crate) fn generate_coverage_report(test_dir: &Path) -> Result<()> {
    // Check if cargo-llvm-cov is installed
    let check = Command::new("cargo")
        .arg("llvm-cov")
        .arg("--version")
        .output();

    if check.is_err() || !check.unwrap().status.success() {
        println!("{} cargo-llvm-cov not found", "⚠".yellow());
        println!("Install with: cargo install cargo-llvm-cov");
        println!("Skipping coverage report...");
        return Ok(());
    }

    // Generate coverage
    let output = Command::new("cargo")
        .arg("llvm-cov")
        .arg("test")
        .arg("--html")
        .current_dir(test_dir)
        .output()?;

    if output.status.success() {
        // Copy coverage report to project directory
        let source_dir = test_dir.join("target/llvm-cov");
        let dest_dir = std::path::Path::new("target/llvm-cov");

        if source_dir.exists() {
            // Create destination directory
            std::fs::create_dir_all(dest_dir)?;

            // Copy the coverage report
            if let Err(e) = copy_dir_recursive(&source_dir, dest_dir) {
                println!("{} Failed to copy coverage report: {}", "⚠".yellow(), e);
            } else {
                println!("{} Coverage report generated", "✓".green());
                println!("  Open: target/llvm-cov/html/index.html");
            }
        } else {
            println!(
                "{} Coverage report not found at expected location",
                "⚠".yellow()
            );
        }
    } else {
        println!("{} Coverage generation failed", "✗".red());
        print!("{}", String::from_utf8_lossy(&output.stderr));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_compiled_run_checks_the_selected_count() {
        // pins the call site: deleting the guard from the run keeps every other test green
        let run = include_str!("mod.rs");
        assert!(
            run.contains("test_reporting::check_selected_ran(names, &test_results)"),
            "the compiled `--reaching` run no longer calls check_selected_ran"
        );
    }

    #[test]
    fn every_selected_test_reported_passes_the_count_check() {
        let out = "running 2 tests\ntest area_test::test_area ... ok\ntest lib::inner::test_b ... ignored\n\n\
                   test result: ok. 1 passed; 0 failed; 1 ignored; 0 measured; 5 filtered out\n";
        let results = parse_test_output(out, "");
        assert_eq!(
            check_selected_ran(
                &paths(&["area_test::test_area", "lib::inner::test_b"]),
                &results
            ),
            Ok(())
        );
    }

    #[test]
    fn a_selected_path_libtest_did_not_run_fails_the_count_check() {
        // the inline-mod test's computed path matched nothing: libtest ran one test and exited 0
        let out = "running 1 test\ntest area_test::test_area ... ok\n\n\
                   test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 6 filtered out\n";
        let results = parse_test_output(out, "");
        let err = check_selected_ran(
            &paths(&["area_test::test_area", "lib::wrong::test_b"]),
            &results,
        )
        .expect_err("a selected test that did not run must fail the run");
        assert!(
            err.contains("selected 2 test(s) but libtest ran 1"),
            "{err}"
        );
        assert!(
            err.contains("lib::wrong::test_b") && !err.contains("area_test::test_area"),
            "{err}"
        );
    }

    #[test]
    fn failed_and_ignored_tests_count_as_run() {
        let out = "test a ... ok\ntest b ... FAILED\ntest c ... FAILED\ntest d ... ignored\n\
                   test result: FAILED. 1 passed; 2 failed; 1 ignored; 0 measured; 0 filtered out\n";
        assert_eq!(
            check_selected_ran(&paths(&["a", "b", "c", "d"]), &parse_test_output(out, "")),
            Ok(())
        );
    }

    #[test]
    fn counts_add_up_over_test_programs_and_only_result_lines_are_read() {
        let out = "test a ... ok\ntest b ... FAILED\ntest c ... ignored, needs a network\n\
                   test result: FAILED. 3 passed; 4 failed; 5 ignored; 0 measured\n\
                   test result: ok. 10 passed; 20 failed; 30 ignored; 0 measured\n\
                   my test a2 ... ok\ntest d is slow\ntest ... ok\n\
                   passed; failed; ignored; test result: none\n\
                   passed; test result: none\nfailed; test result: none\nignored; test result: none\n";
        let r = parse_test_output(out, "");
        assert_eq!((r.passed, r.failed, r.ignored), (13, 24, 35));
        let mut each: Vec<(&str, &str)> = r
            .individual_results
            .iter()
            .map(|(n, s)| (n.as_str(), s.as_str()))
            .collect();
        each.sort_unstable();
        assert_eq!(each, [("a", "passed"), ("b", "failed"), ("c", "ignored")]);
    }
}
