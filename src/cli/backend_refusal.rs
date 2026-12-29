//! A `cargo build` of the generated crate failed: who is at fault, in what words, and what to attach to a bug report.
//!
//! Every compiled path that reaches cargo (`wj build` with and without `--check` and `--json`, `wj run --compiled`,
//! `wj run --verify`) reports a refusal through [`report`]. The front end is asked first ([`super::check::accepts`]): a program it
//! refuses keeps the translated errors, a program it accepts met a bug in the compiler (`diagnostics::backend_refusal`).

use crate::diagnostics::backend_refusal::{at_unjudged, internal_error, place, Place, INTERNAL};
use crate::diagnostics::rustc_map::{self, SourceCache};
use crate::diagnostics::{codes, Category, Diagnostic, Severity};
use crate::error_mapper::{DiagnosticLevel, ErrorMapper, WindjammerDiagnostic};
use crate::module_system::{GENERATED_LIB_RS_HEADER, GENERATED_MOD_RS_HEADER};
use crate::package::rust_surface::{self, RustCrates};
use crate::package::Entry;
use crate::source_map::SourceMap;
use std::path::{Path, PathBuf};

/// The errors of a failed build of the generated crate.
pub struct Refusal {
    pub diagnostics: Vec<Diagnostic>,
    /// No compiler error was found in cargo's output (a dependency that could not be fetched, a linker): cargo's own
    /// text is the only account of the failure.
    pub unparsed: bool,
    /// The front end accepts the program, so its errors are the compiler's.
    pub accepted: bool,
}

/// The program that was built and where its Rust went.
pub struct Built<'a> {
    pub source: &'a Path,
    pub output_dir: &'a Path,
}

impl Built<'_> {
    /// The directory relative `.wj` paths are relative to.
    fn root(&self) -> &Path {
        if self.source.is_dir() {
            self.source
        } else {
            self.source.parent().unwrap_or(Path::new("."))
        }
    }
}

/// Judge the output (`cargo --message-format=json`, stderr and stdout) of a failed build.
pub fn report(built: &Built<'_>, cargo_output: &str) -> Refusal {
    let maps =
        super::build::load_source_maps_quiet(built.output_dir).unwrap_or_else(|_| SourceMap::new());
    let errors: Vec<WindjammerDiagnostic> = ErrorMapper::new(maps)
        .map_rustc_output(cargo_output)
        .into_iter()
        .filter(|d| d.level == DiagnosticLevel::Error)
        .collect();
    if errors.is_empty() {
        let said = "the generated code failed to compile and the error could not be parsed";
        return Refusal {
            diagnostics: vec![Diagnostic::new(INTERNAL, Severity::Error, said)],
            unparsed: true,
            accepted: false,
        };
    }
    let accepted = super::check::accepts(built.source);
    let mut sources = SourceCache::with_root(built.root());
    let translated: Vec<(&WindjammerDiagnostic, Diagnostic)> = errors
        .iter()
        .map(|e| (e, rustc_map::from_windjammer(e, &mut sources)))
        .collect();
    if !accepted {
        return Refusal {
            diagnostics: translated.into_iter().map(|(_, d)| d).collect(),
            unparsed: false,
            accepted,
        };
    }
    let libraries = crate::check::effects::manifest_path(built.source)
        .and_then(|m| m.parent().map(|dir| rust_surface::load(dir, Entry::Run)))
        .unwrap_or_default();
    let mut attached = None;
    let mut out = Vec::new();
    let mut first = true;
    for (error, d) in translated {
        let Some(file) = generated_file(built, error) else {
            // Rust the package wrote itself, or a crate it depends on: not the compiler's output
            out.push(d);
            continue;
        };
        if says_what_is_missing(&d) {
            out.push(d);
            continue;
        }
        let Place { at, in_function } = unjudged_near(&file, error, &libraries);
        if let Some(what) = at {
            out.push(at_unjudged(d, &what));
            continue;
        }
        if first {
            attached = attach(built, cargo_output, &errors);
        }
        out.push(internal_error(d, &in_function, attached.as_deref(), first));
        first = false;
    }
    Refusal {
        diagnostics: out,
        unparsed: false,
        accepted,
    }
}

/// The backend's own text for its messages, as cargo prints them.
pub fn rendered(cargo_output: &str) -> String {
    said(cargo_output, |_| true).concat()
}

/// The rendered text of the compiler messages of `cargo_output` whose level passes `keep`.
fn said(cargo_output: &str, keep: impl Fn(&str) -> bool) -> Vec<String> {
    let messages = cargo_output
        .lines()
        .filter_map(|l| serde_json::from_str::<crate::error_mapper::CargoMessage>(l).ok());
    let kept = messages
        .filter_map(|m| m.message)
        .filter(|m| keep(&m.level));
    kept.filter_map(|m| m.rendered).collect()
}

/// The file of an error's primary place when the compiler wrote it for this program: it is in the generated crate and has
/// a line map, or begins as the module roots the build writes do, or a `.wj` file of the program generates it.
fn generated_file(built: &Built<'_>, error: &WindjammerDiagnostic) -> Option<PathBuf> {
    let named = Path::new(
        &error
            .generated_spans
            .iter()
            .find(|s| s.is_primary)?
            .file_name,
    );
    let inside = match (named.is_absolute(), std::fs::canonicalize(built.output_dir)) {
        (true, Ok(out)) => std::fs::canonicalize(named)
            .ok()?
            .strip_prefix(out)
            .ok()?
            .to_path_buf(),
        _ => named.to_path_buf(),
    };
    let file = built.output_dir.join(&inside);
    let root_file = || {
        std::fs::read_to_string(&file).is_ok_and(|t| {
            t.starts_with(GENERATED_MOD_RS_HEADER) || t.starts_with(GENERATED_LIB_RS_HEADER)
        })
    };
    let from_source = || {
        let wj = inside.with_extension("wj");
        built.root().join(&wj).is_file() || built.root().join("src").join(&wj).is_file()
    };
    // a library crate names its files relative to its own directory: `src/lib.rs` there is not ours
    let ours = file.is_file() && (map_of(&file).is_file() || root_file() || from_source());
    ours.then_some(file)
}

fn map_of(rust_file: &Path) -> PathBuf {
    rust_file.with_extension("rs.map")
}

/// An internal error of its own code: the generator refused to guess and wrote what it lacks (`WJ0098`, a signature).
fn says_what_is_missing(d: &Diagnostic) -> bool {
    d.code != INTERNAL && codes::lookup(&d.code).is_some_and(|i| i.category == Category::Internal)
}

/// Where the error lies with respect to what the front end does not judge: the calls the generator listed in the line
/// map, and the items of Rust libraries that no surface declares.
fn unjudged_near(file: &Path, error: &WindjammerDiagnostic, libraries: &RustCrates) -> Place {
    let Ok(rust) = std::fs::read_to_string(file) else {
        return Place::default();
    };
    let spans = &error.generated_spans;
    let Some(primary) = spans.iter().find(|s| s.is_primary) else {
        return Place::default();
    };
    let map = SourceMap::load_from_file(map_of(file)).unwrap_or_else(|_| SourceMap::new());
    let here: Vec<_> = spans
        .iter()
        .filter(|s| s.file_name == primary.file_name)
        .cloned()
        .collect();
    let undeclared = |library: &str, item: &str| {
        let declared =
            |s: &rust_surface::Surface| s.get(item).is_some() || s.types.iter().any(|t| t == item);
        libraries.is_rust_crate(library)
            && !libraries.is_generated(library)
            && !libraries.surface(library).is_some_and(declared)
    };
    place(&rust, &here, map.open_calls(), &undeclared)
}

/// Write the file to attach to a bug report and return its path: the program, the generated Rust the backend refused and
/// what the backend said. One entry per program in `<cache root>/reports`; it never leaves this machine by itself.
fn attach(
    built: &Built<'_>,
    cargo_output: &str,
    errors: &[WindjammerDiagnostic],
) -> Option<PathBuf> {
    let inputs = crate::check::program_inputs(built.source).ok()?;
    let mut generated: Vec<PathBuf> = errors
        .iter()
        .filter_map(|e| generated_file(built, e))
        .collect();
    generated.push(built.output_dir.join("Cargo.toml"));
    generated.sort();
    generated.dedup();
    let generated: serde_json::Map<String, serde_json::Value> = generated
        .iter()
        .filter_map(|p| {
            Some((
                p.strip_prefix(built.output_dir).ok()?.display().to_string(),
                std::fs::read_to_string(p).ok()?.into(),
            ))
        })
        .collect();
    let text = serde_json::to_string_pretty(&serde_json::json!({
        "compiler": crate::toolchain::identity::current().version_line(),
        "reproduce": "write the files under `program` to an empty directory and run `wj build . --check` there",
        "program": relative_to_common_dir(&inputs),
        "generated": generated,
        "backend_said": said(cargo_output, |level| level == "error"),
    }))
    .ok()?;
    // the program and the compiler, so building and running one program share a report
    let key = super::verdict::program_key(built.source)?;
    let dir = crate::cargo_cache::entries::reports_dir();
    std::fs::create_dir_all(&dir).ok()?;
    crate::cargo_cache::entries::write(
        &dir,
        &key,
        &text,
        crate::cargo_cache::entries::REPORTS_MAX_ENTRIES,
    );
    crate::cargo_cache::entries::file_in(&dir, &key).filter(|p| p.is_file())
}

/// The inputs keyed by their path below the directory they all share, so no path of this machine is in a report.
fn relative_to_common_dir(
    inputs: &[(String, String)],
) -> serde_json::Map<String, serde_json::Value> {
    let parent = |f: &str| {
        Path::new(f)
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default()
    };
    let mut shared = inputs.first().map(|(f, _)| parent(f)).unwrap_or_default();
    for (f, _) in inputs {
        while !Path::new(f).starts_with(&shared) && shared.pop() {}
    }
    inputs
        .iter()
        .map(|(f, text)| {
            (
                Path::new(f)
                    .strip_prefix(&shared)
                    .unwrap_or(Path::new(f))
                    .display()
                    .to_string(),
                text.clone().into(),
            )
        })
        .collect()
}
