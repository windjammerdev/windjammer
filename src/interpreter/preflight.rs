//! Load-time detection of features the interpreter does not run (the `Unsupported` entries of
//! `features.rs`), so `wj run` can choose the compiled path *before* the program has any effect.
//!
//! Each check is exact for its feature: keywords come from the compiler's lexer, call targets from the
//! shared resolver. Every error names the registry id, and `tests/interpreter_features_test.rs` asserts
//! that each `Unsupported` probe is caught here (at load), while no `Supported` probe is.

use super::error::{ErrorKind, RuntimeError, Span};
use super::project::LoadedFile;
use crate::resolve::{DefId, DefKind, Reason, Res, ResolvedProgram};

/// Prefix of every preflight message; the runner keys the compiled fallback on [`is_preflight`].
pub const TAG: &str = "not interpreted yet";

pub fn is_preflight(e: &RuntimeError) -> bool {
    e.kind == ErrorKind::Unsupported && e.message.starts_with(TAG)
}

pub(crate) fn err(id: &str, what: String, file: &std::path::Path, line: usize, column: usize) -> RuntimeError {
    let mut e = RuntimeError::new(ErrorKind::Unsupported, format!("{}: {} [{}]", TAG, what, id));
    e.span = Some(Span { file: file.to_string_lossy().to_string(), line, column });
    e
}

/// The one refusal for an `extern fn` nothing serves. The load preflight records it (with the first call site's span) for the
/// up-front warning; the call raises it (`call.rs`, the call's own span is added by `annotate`). One id, one message.
pub(crate) fn unserved_extern(name: &str, span: Option<Span>) -> RuntimeError {
    let mut e = RuntimeError::new(
        ErrorKind::Unsupported,
        format!("{}: call to `extern fn {}` (no host bridge provides it and the C library cannot serve its signature) [ffi.extern_fn]", TAG, name),
    );
    e.span = span;
    e
}

/// What a crate's declared `.wji` surface says of a name.
pub enum Surface {
    /// The surface declares it (a function or an opaque type).
    Declared,
    /// The crate has a surface and it does not declare the name.
    Absent,
    /// The crate has no surface to read.
    NoSurface,
}

/// A call the load found no one to run. An interpreted run goes on, warns with these up front, and traps at the call if it
/// executes; the default `wj run` takes the compiled path instead, before any effect.
pub(crate) struct Unserved {
    /// The extern's name, or the crate call's path (`strsim::levenshtein`).
    pub name: String,
    pub what: UnservedKind,
    /// What the call raises, with the span of the first call site.
    pub error: RuntimeError,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum UnservedKind {
    Extern,
    CrateCall,
}

/// The one refusal for a call into a Rust crate dependency that the crate host does not serve: recorded at load, raised at the
/// call (`Interpreter::call_builtin_fn`), like [`unserved_extern`].
pub(crate) fn unserved_crate_call(path: &str, span: Option<Span>) -> RuntimeError {
    let head = path.split("::").next().unwrap_or(path);
    let mut e = RuntimeError::new(ErrorKind::Unsupported, format!("{TAG}: call into Rust crate dependency `{head}` (`{path}`) [deps.rust_crate]"));
    e.span = span;
    e
}

/// Record an `extern fn` nothing serves, once per extern, at the first place the program uses it.
fn note_unserved(
    resolved: &ResolvedProgram<'static>,
    def: DefId,
    loc: Option<&crate::source_map::Location>,
    bridged: &dyn Fn(&str) -> bool,
    deferred: &mut Vec<Unserved>,
) {
    let name = &resolved.collected.defs.get(def).name;
    if bridged(name) {
        return;
    }
    let (file, line, col) = loc
        .map(|l| (l.file.clone(), l.line, l.column))
        .unwrap_or_default();
    let span = Span {
        file: file.to_string_lossy().to_string(),
        line,
        column: col,
    };
    note(deferred, name, UnservedKind::Extern, unserved_extern(name, Some(span)));
}

/// First registry-unsupported feature used by the program, if any.
/// `crate_fn`: does the crate host serve this `crate::function` path (ADR-0031).
/// `std_fn`: does the interpreter implement this `std::module::function` path.
/// `in_reach`: the functions a call written so reaches in that module without a named import (`Interpreter::functions_in_reach`).
/// `surface`: what the declared `.wji` surface of a crate says of a name (`crate`, `name`).
/// `deferred`: an `extern fn` or a Rust crate function nothing serves is recorded there (once per name, at its first call site)
/// instead of refusing the program: one panel that draws with a crate must not stop every test of its package. It feeds only the
/// up-front warning (`Interpreter::unserved_call_warnings`): the trap is decided at the call itself (`call.rs`), from the load's own record, by the same
/// predicates (`Interpreter::extern_served`, `Interpreter::crate_call_unserved`), so every route to the call reaches it.
pub(crate) fn check(
    _files: &[LoadedFile],
    resolved: &ResolvedProgram<'static>,
    rust_crates: &[String],
    crate_fn: &dyn Fn(&str) -> bool,
    bridged: &dyn Fn(&str) -> bool,
    std_fn: &dyn Fn(&str) -> bool,
    in_reach: &dyn Fn(DefId, &str) -> Vec<String>,
    surface: &dyn Fn(&str, &str) -> Surface,
    deferred: &mut Vec<Unserved>,
) -> Result<(), RuntimeError> {
    for call in &resolved.calls {
        let loc = call.location.as_ref();
        let at = |id: &str, what: String| {
            let (file, line, col) = loc.map(|l| (l.file.clone(), l.line, l.column)).unwrap_or_default();
            err(id, what, &file, line, col)
        };
        let span = || {
            let (file, line, column) = loc.map(|l| (l.file.clone(), l.line, l.column)).unwrap_or_default();
            Span { file: file.to_string_lossy().to_string(), line, column }
        };
        match &call.res {
            Res::Def(d) if resolved.collected.defs.get(*d).kind == DefKind::ExternFn => {
                note_unserved(resolved, *d, loc, bridged, deferred)
            }
            Res::Unresolved(Reason::External(path)) => {
                // `use std::http::*` makes every bare name look external; intrinsics (`println`...) are not std members
                if !call.callee.contains("::") && super::intrinsics::Intrinsic::from_call_name(&call.callee).is_some() {
                    continue;
                }
                // the resolver cannot know what the glob of a crate brings in, nor which of two globs has the name; the
                // functions the call can run decide
                let reached = in_reach(call.module, &call.callee);
                if matches!(&reached[..], [one] if crate_fn(one) || std_fn(one)) {
                    continue;
                }
                if reached.len() > 1 && reached.iter().any(|p| crate_fn(p)) {
                    return Err(at("deps.rust_crate", super::call::ambiguous_globs(&call.callee, &reached)));
                }
                let head = path.split("::").next().unwrap_or("");
                if rust_crates.iter().any(|c| c == head) {
                    // name the call (`strsim::levenshtein`), not only the import (`strsim`): ADR-0026
                    let called = match call.callee.split_once("::") {
                        Some((_, rest)) if !path.ends_with(&format!("::{rest}")) => format!("{}::{}", path, rest),
                        // `use vs::deep::low as seven`: the import names the function itself
                        _ if !call.callee.contains("::") && !crate_fn(path) && !path.ends_with(&format!("::{}", call.callee)) => format!("{}::{}", path, call.callee),
                        _ => path.clone(),
                    };
                    // ADR-0031: a function the crate host serves runs interpreted
                    if crate_fn(&called) {
                        continue;
                    }
                    // a name no `use` or item declares, reached only through a glob: what the crate's declared surface
                    // says decides. Declared (but not carriable here): the crate report below. Absent from a surface:
                    // unresolved. No surface to read: the glob may not export it, which is all that is known.
                    if let Some((name, glob)) = only_through_glob(resolved, call, path) {
                        let what = match surface(head, &name) {
                            Surface::Declared => None,
                            Surface::Absent if call.callee.contains("::") => Some(format!("failed to resolve: use of undeclared type `{name}` (E0433): no `use` or item declares it and the surface of `{head}` has no such type; import it explicitly")),
                            Surface::Absent => Some(format!("cannot find function `{name}` in this scope (E0425): no `use` or item declares it and the surface of `{head}` has no such function; import it explicitly")),
                            Surface::NoSurface => Some(format!("`{name}` is declared by no `use` or item here, and `use {glob}::*` may not export it (`{head}` has no declared surface to check); import it explicitly")),
                        };
                        if let Some(what) = what {
                            return Err(at("resolve.unresolved_name", what));
                        }
                    }
                    note(deferred, &called, UnservedKind::CrateCall, unserved_crate_call(&called, Some(span())));
                    continue;
                }
                // `std::module::function(..)` (module segment lowercase; type paths like `HashMap::new` are not
                // module functions) that the interpreter's std registry does not provide
                // The reason carries the import target (`std::http`); the rest of the written callee
                // (`http::serve_fn`) names the member.
                let full = match call.callee.split_once("::") {
                    Some((_, rest)) => format!("{}::{}", path, rest),
                    None => path.clone(),
                };
                let segs: Vec<&str> = full.split("::").collect();
                let lower = |s: &str| s.chars().next().is_some_and(|c| c.is_ascii_lowercase());
                let module_fn = segs.len() >= 3 && head == "std" && lower(segs[segs.len() - 2]) && lower(segs[segs.len() - 1]);
                if module_fn && !std_fn(&full) {
                    let id = if segs[1] == "http" { "std.http_network" } else { "std.module_fn" };
                    return Err(at(id, format!("`{}` is not implemented by the interpreter", full)));
                }
            }
            _ => {}
        }
    }
    // An `extern fn` named as a value (`let g = host_only; apply(g, 1)`) is used as surely as one called: the resolver
    // records it (`fn_refs`) the way it records a call, and it is judged by the same rule, so a program that only passes
    // the extern along still gets the compiled path.
    for r in &resolved.fn_refs {
        if let Res::Def(d) = r.res {
            if resolved.collected.defs.get(d).kind == DefKind::ExternFn {
                note_unserved(resolved, d, r.location.as_ref(), bridged, deferred);
            }
        }
    }
    Ok(())
}

/// The first name of `call`'s callee and the glob import it came through, when no `use` or item of the call's module
/// declares that name and `path` (the external path it resolved to) is that glob's module with the name added.
fn only_through_glob(resolved: &ResolvedProgram<'static>, call: &crate::resolve::CallResolution, path: &str) -> Option<(String, String)> {
    use crate::resolve::Binding;
    let name = call.callee.split("::").next()?;
    let scope = resolved.collected.modules.get(&call.module)?;
    if scope.items.contains_key(name) || scope.uses.iter().any(|u| u.binding == Binding::Named(name.to_string())) {
        return None;
    }
    let module = path.strip_suffix(name)?.strip_suffix("::")?;
    scope.uses.iter().find(|u| u.binding == Binding::Glob && u.segments.join("::") == module).map(|u| (name.to_string(), u.segments.join("::")))
}

fn note(deferred: &mut Vec<Unserved>, name: &str, what: UnservedKind, error: RuntimeError) {
    if !deferred.iter().any(|u| u.what == what && u.name == name) {
        deferred.push(Unserved { name: name.to_string(), what, error });
    }
}
