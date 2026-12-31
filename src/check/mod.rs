//! `wj check`: the front end of the compiler as a standalone, rustc-free checker.
//! See `MODULE.md` and `docs/DIAGNOSTICS.md`.

mod ambient;
pub mod build_gates;
mod cache;
mod dep_imports;
mod dep_sources;
pub mod durable_sites;
pub mod effects;
pub mod files;
pub mod scope;
mod file_cache;
mod fix;
pub(crate) mod front;
mod test_api;
pub use test_api::{compiler_identity_of, taint_findings_sources, uninstall_shared_cache};
mod borrow_moves;
pub mod moves;
mod placement;
mod program;
pub use program::Program;
pub mod locate;
pub mod local_mut;
mod project;
mod rust_calls;
mod rust_surface_health;
mod for_iterable;
mod internal_std;
mod match_variants;
pub mod run_cache;
pub mod shared_cache;
pub(crate) mod std_calls;
pub mod taint;
mod loop_mutation;
mod tasks;
pub(crate) mod semantic;
pub(crate) use semantic::visit;
pub mod watch;
pub mod widths;

mod own_names;

use crate::diagnostics::{Diagnostic, Report};
use anyhow::Result;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

pub use crate::resolve::ImportStarts;
pub use fix::{apply_fixes, FixOutcome};
pub use own_names::CODE as REPLACED_BUILT_IN;

#[derive(Debug, Clone)]
pub struct CheckOptions {
    pub use_cache: bool,
    /// The working directory the caches key on (`None`: the process's). A test that checks many projects in one
    /// process names each project's directory here instead of changing the process's.
    pub cwd: Option<PathBuf>,
}

impl CheckOptions {
    pub fn new(use_cache: bool) -> Self {
        Self { use_cache, cwd: None }
    }
}

impl Default for CheckOptions {
    fn default() -> Self {
        Self::new(true)
    }
}

pub struct Checked {
    pub report: Report,
    /// What the directory walk left out (generated and ignored directories).
    pub scope: scope::Scope,
    /// Source text of every checked file, for rendering excerpts.
    pub sources: HashMap<String, String>,
}

/// Check a `.wj` file or a project directory. No cargo, no rustc, no generated code.
pub fn check_path(path: &Path, opts: &CheckOptions) -> Result<Checked> {
    check_path_with(path, opts, false)
}

/// As `check_path`; `no_ignore` also reads generated and git-ignored directories (`wj check --no-ignore`).
pub fn check_path_with(path: &Path, opts: &CheckOptions, no_ignore: bool) -> Result<Checked> {
    let start = Instant::now();
    crate::debug_env::phase("check-inputs-start");
    let (paths, scope) = files::collect_scoped(path, no_ignore)?;
    let mut checked = check_program(&Program::of(path, &paths)?, opts);
    checked.scope = scope;
    checked.report.summary.elapsed_ms = start.elapsed().as_millis() as u64;
    Ok(checked)
}

/// As `check_path`, over a program that is already read (and perhaps parsed): the same diagnostics and the same cache
/// entries, without reading or parsing it again, whatever the number of entry points that share the program (the
/// interpreted `wj test` gate).
pub fn check_program(program: &Program, opts: &CheckOptions) -> Checked {
    // the platform clock port: the browser playground (wasm32) reaches this through the interpreted run's gate,
    // and has no clock (tests/wasm_clock_gate_test.rs)
    let start = crate::platform::Epoch::now();
    let path = program.root.as_path();
    let fp = cache::fingerprint(&cache::relative_inputs(path, &keyed_inputs(program)));
    crate::debug_env::phase("check-inputs");
    let cached = if opts.use_cache { cache::load(path, &fp, opts.cwd.as_deref()) } else { None };
    let was_cached = cached.is_some();
    let diagnostics = match cached {
        Some(d) => d,
        None => {
            let r = run_with(program, opts.use_cache, opts.cwd.as_deref());
            if opts.use_cache {
                cache::store(path, &fp, r.use_depth, r.ambient.as_deref(), &r.diagnostics);
            }
            r.diagnostics
        }
    };
    let mut checked = program.checked(diagnostics);
    let files = program.sources.len();
    checked.report.summary.files_checked = files;
    checked.report.summary.files_cached = if was_cached { files } else { 0 };
    checked.report.summary.elapsed_ms = start.elapsed().as_millis() as u64;
    checked
}

/// Every input of a check of `program` as (path, text) pairs: its sources, the manifest, the lock file, dependency
/// sources and Rust crate surfaces (ADR-0026), which change what the effect pass reports.
fn keyed_inputs(program: &Program) -> Vec<(String, String)> {
    let path = program.root.as_path();
    let mut keyed = program.sources.clone();
    if let Some(manifest) = effects::manifest_path(path) {
        let dir = manifest.parent().unwrap_or(path).to_path_buf();
        for extra in [
            manifest.clone(),
            dir.join(crate::ir::effect_facts::lock::LOCK_FILE),
        ]
        .into_iter()
        .chain(dep_sources::input_paths(&dir))
        .chain(crate::package::rust_surface::surface_files(&dir))
        .chain(internal_std::other_inputs(&dir))
        {
            if let Ok(t) = std::fs::read_to_string(&extra) {
                keyed.push((extra.display().to_string(), t));
            }
        }
    }
    keyed
}

/// Every input of the program at `path` (see `keyed_inputs`) with canonical paths, so that two spellings of one
/// program (`main.wj`, `./main.wj`, an absolute path) give the same list. Used to key compiled verdicts.
pub fn program_inputs(path: &Path) -> Result<Vec<(String, String)>> {
    let keyed = keyed_inputs(&Program::at(path)?);
    let canon = |f: String| std::fs::canonicalize(&f).map(|p| p.display().to_string()).unwrap_or(f);
    let mut out: Vec<(String, String)> = keyed.into_iter().map(|(f, t)| (canon(f), t)).collect();
    out.sort();
    Ok(out)
}

/// Identity of this compiler build (version, executable path, size and modification time), the same one the
/// check caches use.
pub fn compiler_identity() -> String {
    cache::identity()
}

/// `f` with the panic message silenced (a check that panics on a file reports nothing for it).
fn silent<T>(f: impl FnOnce() -> T) -> T {
    crate::quiet_panics::quietly(f)
}

/// ADR-0026: errors in calls into Rust crates that have a signature surface (and in the surfaces themselves),
/// what a build stops on before generating code. Cheap when the project has no surface (no file is parsed).
fn rust_crate_calls(program: &Program) -> Result<Checked> {
    let crates = effects::manifest_path(&program.root)
        .and_then(|m| {
            m.parent()
                .map(|d| crate::package::rust_surface::load(d, crate::package::Entry::Test))
        })
        .unwrap_or_default();
    let mut out = Vec::new();
    if !crates.surfaces.is_empty() {
        let refs: Vec<&front::Parsed> = program.parsed().iter().collect();
        // the index `wj check` builds: shaders are not part of it
        let idx = project::semantic_index(&program.root, &program.code());
        rust_calls::run(&crates, &idx, &refs, &mut out);
    }
    let mut checked = program.checked(finish(out));
    checked.sources.extend(crates.surfaces.iter().map(|s| (s.path.display().to_string(), s.text.clone())));
    Ok(checked)
}

/// ADR-0002: the `WJ0051` diagnostics (local bindings changed without `mut`) of the program at `path`, exactly as
/// `wj check` reports them; `wj fix` reads these. No cache, no other check.
pub fn local_mutability(path: &Path) -> Result<Checked> {
    Ok(mutability(&Program::at(path)?))
}

/// The mutation diagnostics (WJ0051, WJ0203, WJ0208) of `program`, exactly as `wj check` reports them.
fn mutability(program: &Program) -> Checked {
    program.checked(local_mutability_at(program, Some(&program.root)))
}

/// The `WJ0006` diagnostics for bare `use` of a module that does not exist (`use state_model` with no such module
/// beside the file or in the project, in the standard library or in `wj.toml`), of `use std::<name>` std does not have,
/// and of an internal std module named by the program or a dependency (`internal_std`), exactly as `wj check` reports them.
fn missing_modules(program: &Program) -> Checked {
    program.checked(silent(|| {
        finish(project::module_imports_only(
            &program.root,
            program.parsed(),
        ))
    }))
}

/// The refusals of `internal_std` (`WJ0006`): an internal std module (`std::caps`) named by the program or a dependency,
/// and `use std::<name>` std does not have (`stdlib_surface::std_modules::exists`) in the program's own files; and with
/// `paths`, those of `std_calls::refusals` for a `std::` path, call or import naming something std does not declare. Exactly as `wj check`
/// reports them. `wj run --compiled` runs both before it generates code; `wj build` runs the path part (the module part
/// is in `missing_modules`).
fn std_names(program: &Program, modules: bool, paths: bool) -> Checked {
    program.checked(silent(|| {
        let refs = program.code();
        let mut out = Vec::new();
        if modules {
            internal_std::run(&program.root, &refs, true, &mut out);
        }
        if paths {
            // a path std does not declare would lower to Rust's own `std`, past the effect analysis and the grant
            // (`WJ0006`, and `WJ0002` for a function a module of the function table does not have: `std::fs::hard_link`)
            std_calls::refusals(&program.root, &refs, &mut out);
            std_calls::dependency_refusals(&program.root, &mut out);
        }
        finish(out)
    }))
}

/// The `WJ0210` diagnostics (a `for` loop over a value that is not iterable), exactly as `wj check` reports them.
fn for_iterable(program: &Program) -> Checked {
    program.checked(silent(|| {
        finish(project::for_iterable_only(&program.root, program.parsed()))
    }))
}

/// The `WJ0035` diagnostics (an iterator used as a list), exactly as `wj check` reports them.
fn iterator_as_list(program: &Program) -> Checked {
    program.checked(silent(|| {
        finish(project::iterator_as_list_only(
            &program.root,
            program.parsed(),
        ))
    }))
}

/// The resolver-backed diagnostics a build stops on before generating code, exactly as `wj check` reports them:
/// `WJ0013` (a call with the wrong number of arguments), `WJ0002` (a call into a module the file has not imported),
/// `WJ0225` (an import that could start at two modules), `WJ0019` (a private item called, imported or
/// re-exported outside its module) and `WJ0194` (a name the program reaches through an implicit module re-export). The
/// `W0022` warnings (a declaration that replaces a built-in name) are printed with them.
fn resolver_errors(program: &Program) -> Checked {
    let mut found = resolver_findings(program);
    // WJ0223 and the extension rule's WJ0015 (`project::extension_call_diagnostics`): one rule for both engines
    found.retain(|d| {
        matches!(
            d.code.as_str(),
            "WJ0013"
                | "WJ0019"
                | "WJ0194"
                | "WJ0223"
                | "WJ0015"
                | own_names::CODE
                | crate::resolve::UNCLEAR_IMPORT
        ) || d.message.starts_with(project::UNKNOWN_MODULE)
    });
    program.checked(finish(found))
}

/// Every name-resolution diagnostic of `program`.
fn resolver_findings(program: &Program) -> Vec<Diagnostic> {
    let refs = program.code();
    let by_file: HashMap<String, &front::Parsed> = refs.iter().map(|p| (p.file.clone(), *p)).collect();
    let mut found = Vec::new();
    project::resolve_phase(&program.root, &refs, &by_file, &mut found);
    found
}

/// Where every bare import of the program at `path` (a file or a project directory) starts, by the same resolution as
/// `wj check` and the interpreter: the import writer of the compiled build reads this. Files are named canonically.
/// Reads and parses the program; a build that has parsed it already asks `import_starts_of`.
pub fn import_starts(path: &Path) -> ImportStarts {
    let Ok(program) = Program::at(path) else {
        return Default::default();
    };
    silent(|| {
        let files: Vec<(&Path, &crate::parser::Program<'static>)> = program
            .parsed()
            .iter()
            .map(|p| (Path::new(&p.file), &p.program))
            .collect();
        import_starts_of(&program.root, &files)
    })
}

/// `import_starts` for the program at `root` that the caller has parsed (each file's path with its program): no file is
/// read or parsed again. GPU shader files are not part of the program, as in `wj check`.
pub fn import_starts_of(
    root: &Path,
    files: &[(&Path, &crate::parser::Program<'static>)],
) -> ImportStarts {
    let code: Vec<(&Path, &crate::parser::Program<'static>)> = files
        .iter()
        .filter(|(_, program)| !project::is_shader_program(program))
        .copied()
        .collect();
    silent(|| project::import_starts(root, &code))
}

/// The `WJ0194` diagnostics (a name used through a module that does not re-export it, ADR-0040) of the program at
/// `path`, with their `pub use` fixes: the input of `wj fix`.
pub fn implicit_reexports(path: &Path) -> Result<Checked> {
    let program = Program::at(path)?;
    let mut found = silent(|| resolver_findings(&program));
    found.retain(|d| d.code == "WJ0194");
    Ok(program.checked(finish(found)))
}

/// How this run shares its analysis (`program_analysis`): `WJ_NO_SHARED_ANALYSIS=1` makes every consumer compute for itself
/// (the differential oracle, output must not change), `WJ_VERIFY_SHARED_ANALYSIS=1` recomputes every reuse and asserts
/// equality. Neither changes what is reported, so neither is part of any cache key.
pub(crate) fn analysis_mode() -> crate::program_analysis::Mode {
    use crate::program_analysis::Mode;
    if crate::debug_env::truthy("WJ_NO_SHARED_ANALYSIS") {
        Mode::Off
    } else if crate::debug_env::truthy("WJ_VERIFY_SHARED_ANALYSIS") {
        Mode::Verify
    } else {
        Mode::Shared
    }
}

/// `local_mutability` over in-memory sources (one program); files that do not parse are left out.
pub fn local_mutability_sources(sources: &[(String, String)]) -> Vec<Diagnostic> {
    local_mutability_at(
        &Program::from_sources(Path::new(""), sources.to_vec()),
        None,
    )
}

/// The local-mutability diagnostics of `program`; `root` names its project (its `wj.toml` names the dependencies whose
/// traits count).
fn local_mutability_at(program: &Program, root: Option<&Path>) -> Vec<Diagnostic> {
    let found = silent(|| {
        let refs = program.code();
        let tables = std::sync::Arc::new(crate::ir::stdlib_tables::StdlibTables::load_or_compute());
        local_mut::run(&refs, tables, &crate::program_analysis::ProgramAnalysis::new(analysis_mode()), root)
    });
    finish(found)
}

/// ADR-0009: the `WJ0173` diagnostics (untrusted data reaching a command, a file path or SQL text), exactly as `wj check`
/// reports them.
fn taint_findings(program: &Program) -> Checked {
    let found = silent(|| {
        let refs = program.code();
        let by_file: HashMap<String, &front::Parsed> = refs.iter().map(|p| (p.file.clone(), *p)).collect();
        let mut found = Vec::new();
        taint::run(&program.root, &refs, &by_file, &mut found);
        found
    });
    program.checked(finish(found))
}

/// ADR-0004 migration (`wj fix`): the WJ0191 (removed `thread { }` / `<-`) and WJ0190 (un-waited task) diagnostics
/// of one file, from the front end alone.
pub fn concurrency_diagnostics(file: &str, text: &str) -> Vec<crate::diagnostics::Diagnostic> {
    let mut out = Vec::new();
    if let Some(p) = front::parse(file, text, &mut out) {
        let ix = crate::diagnostics::SourceIndex::new(file, text);
        tasks::unwaited(&p, &ix, &mut out);
    }
    out.retain(|d| d.code == crate::analyzer::task_structure::CODE || d.code == crate::parser::task_prefix::REMOVED_FORM_CODE);
    out
}

/// Check in-memory sources (used by tests and the LSP).
pub fn check_sources(root: &Path, sources: &[(String, String)]) -> Vec<Diagnostic> {
    run(root, sources)
}

fn run(root: &Path, sources: &[(String, String)]) -> Vec<Diagnostic> {
    run_with(&Program::from_sources(root, sources.to_vec()), false, None).diagnostics
}

struct RunOutput {
    diagnostics: Vec<Diagnostic>,
    use_depth: ambient::UseScope,
    /// Digest of the non-source inputs, taken before the checks ran; `None` when not caching.
    ambient: Option<String>,
}

fn run_with(program: &Program, use_cache: bool, cwd: Option<&Path>) -> RunOutput {
    let (root, parsed) = (program.root.as_path(), program.parsed());
    let mut out = program.syntax_errors().to_vec();
    for p in parsed {
        front::file_checks(p, &mut out);
    }
    crate::debug_env::phase("check-parse");
    let use_depth = ambient::use_depth(parsed.iter().map(|p| &p.program));
    let ambient = if use_cache { ambient::fingerprint(&use_depth, cwd) } else { None };
    let mut memo = ambient.as_deref().map(|a| file_cache::FileMemo::open(root, a));
    project::run(root, parsed, &mut out, memo.as_mut());
    if let Some(mut m) = memo {
        m.retain(&parsed.iter().map(|p| p.file.as_str()).collect());
        m.save();
    }
    RunOutput { diagnostics: finish(out), use_depth, ambient }
}

/// Deterministic order, duplicates removed.
fn finish(mut out: Vec<Diagnostic>) -> Vec<Diagnostic> {
    // `None` (no span) orders before every span, even an empty-file one at 0..0, so the order is total
    let key = |d: &Diagnostic| d.primary_span.as_ref().map(|s| (s.file.clone(), s.byte_start, s.byte_end));
    // The message is part of the sort key, so equal diagnostics are adjacent and `dedup_by` sees them all; with a span,
    // one code at one place is one finding whatever its wording, without one the message tells diagnostics apart.
    out.sort_by(|a, b| key(a).cmp(&key(b)).then_with(|| a.code.cmp(&b.code)).then_with(|| a.message.cmp(&b.message)));
    out.dedup_by(|a, b| a.code == b.code && key(a) == key(b) && (a.primary_span.is_some() || a.message == b.message));
    out
}

#[cfg(test)]
mod finish_tests {
    use super::*;
    use crate::diagnostics::Span;

    fn span(file: &str, start: usize) -> Span {
        Span { file: file.to_string(), byte_start: start, byte_end: start + 1, line_start: 1, col_start: 1 + start, line_end: 1, col_end: 2 + start, label: None }
    }

    #[test]
    fn the_same_code_at_the_same_span_is_one_finding_whatever_the_wording() {
        let out = finish(vec![
            Diagnostic::error("WJ0006", "first wording").at(span("a.wj", 0)),
            Diagnostic::error("WJ0006", "second wording").at(span("a.wj", 0)),
        ]);
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn spanless_diagnostics_of_one_code_with_different_messages_are_kept() {
        let out = finish(vec![Diagnostic::error("WJ0006", "no module `a`"), Diagnostic::error("WJ0006", "no module `b`")]);
        assert_eq!(out.len(), 2);
    }

    #[test]
    fn an_empty_file_span_at_zero_does_not_merge_with_spanless_diagnostics() {
        let out = finish(vec![Diagnostic::error("WJ0006", "no module `a`"), Diagnostic::error("WJ0006", "no module `b`").at(span("", 0))]);
        assert_eq!(out.len(), 2);
    }

    #[test]
    fn exact_duplicates_that_are_not_adjacent_are_merged() {
        let out = finish(vec![
            Diagnostic::error("WJ0006", "no module `a`"),
            Diagnostic::error("WJ0006", "no module `b`"),
            Diagnostic::error("WJ0006", "no module `a`"),
            Diagnostic::error("WJ0006", "no module `b`"),
        ]);
        assert_eq!(out.len(), 2);
    }
}
