//! Parsed files shared between the tests of one `wj test --interpret` run (soundness:
//! `docs/design/interp-soundness/parseshare.md`). Every test runs in a fresh `Interpreter` that loads its whole project;
//! without this each test would lex and parse every file again (and leak each parse). The key is the file's content key
//! (`compiled_facts::content_key`: name, text, renames). It is passed down by the test runner, never a static.

use super::compiled_facts::{content_key, note_parsed};
use super::error::RuntimeError;
use crate::parser::Program;
use crate::resolve::ResolvedProgram;
use crate::source_map::Location;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};

#[derive(Default)]
pub struct ParseShare {
    entries: Mutex<HashMap<String, &'static Program<'static>>>,
    hits: AtomicU64,
    misses: AtomicU64,
    mismatches: AtomicU64,
    /// The resolver's result per program: the files (by the address of their shared parse), the dependency names and
    /// the entry's kind. The bound names do not depend on the test that loads them, so one resolve serves the run.
    resolved: Mutex<HashMap<ResolveKey, Arc<Resolved>>>,
    resolve_hits: AtomicU64,
    resolve_misses: AtomicU64,
    /// Parse afresh on every hit and count a stored parse whose dump differs (the staleness gate).
    verify: bool,
}

impl ParseShare {
    pub fn new() -> Self {
        Self::default()
    }
    /// A share that re-parses every hit and counts a stored parse that differs from the fresh one.
    pub fn verifying() -> Self {
        ParseShare { verify: true, ..Self::default() }
    }
    /// (hits, misses): a miss is one parse run, a hit one skipped.
    pub fn counts(&self) -> (u64, u64) {
        (self.hits.load(Relaxed), self.misses.load(Relaxed))
    }
    /// Hits whose stored parse differed from a fresh one (only counted by a verifying share; must be 0).
    pub fn mismatches(&self) -> u64 {
        self.mismatches.load(Relaxed)
    }
    /// The `[fast]` line of `WJ_JIT_DEBUG` for a test run.
    pub fn line(&self) -> String {
        let (h, m) = self.counts();
        let (rh, rm) = self.resolve_counts();
        format!("[fast] parseshare hits {h} misses {m}\n[fast] resolveshare hits {rh} misses {rm}")
    }

    /// (hits, misses) of `resolved`: a miss is one whole-program resolve run, a hit one skipped.
    pub fn resolve_counts(&self) -> (u64, u64) {
        (
            self.resolve_hits.load(Relaxed),
            self.resolve_misses.load(Relaxed),
        )
    }

    /// The resolver's result for `key`: the shared one, or `resolve()` kept. `key` must name every input of `resolve`
    /// (the parses are shared, so their addresses name their content).
    pub fn resolved(
        &self,
        key: ResolveKey,
        resolve: impl FnOnce() -> ResolvedProgram<'static>,
    ) -> Arc<Resolved> {
        let found = self
            .resolved
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
            .cloned();
        if let Some(r) = found {
            self.resolve_hits.fetch_add(1, Relaxed);
            return r;
        }
        self.resolve_misses.fetch_add(1, Relaxed);
        let r = Arc::new(Resolved::new(resolve()));
        self.resolved
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key, r.clone());
        r
    }

    /// The parse of `source` as `file` with `renames`: the shared one, or parsed and kept (a failure is not kept).
    pub fn parse(&self, source: &str, file: &str, renames: &HashMap<String, String>) -> Result<&'static Program<'static>, String> {
        let key = content_key(file, source, renames);
        let found = self.entries.lock().unwrap_or_else(|e| e.into_inner()).get(&key).copied();
        if let Some(p) = found {
            self.hits.fetch_add(1, Relaxed);
            note_parsed(file, source, renames);
            if self.verify {
                let fresh = super::loader::parse_source_renaming(source, file, renames)?;
                if crate::source_map::elided_debug(&fresh) != crate::source_map::elided_debug(p) {
                    self.mismatches.fetch_add(1, Relaxed);
                }
            }
            return Ok(p);
        }
        self.misses.fetch_add(1, Relaxed);
        let p: &'static Program<'static> = Box::leak(Box::new(super::loader::parse_source_renaming(source, file, renames)?));
        self.entries.lock().unwrap_or_else(|e| e.into_inner()).insert(key, p);
        Ok(p)
    }
}

/// A resolved program with the answer to the checks that read nothing else, so the tests that share the program share
/// the answer too (each check resolves every path of the program again).
pub struct Resolved {
    program: ResolvedProgram<'static>,
    refusal: OnceLock<Option<(String, Option<Location>)>>,
}

impl Resolved {
    pub fn new(program: ResolvedProgram<'static>) -> Self {
        Self {
            program,
            refusal: OnceLock::new(),
        }
    }

    /// Why the program must not load, if it must not: its first use of a private item (the privacy check `wj check` and
    /// `wj build` run: imports, re-exports and calls), else its first use of a name a module does not re-export
    /// (ADR-0040: only an explicit `pub use` does; the check `wj check` runs, WJ0194).
    pub fn refusal(&self) -> Option<RuntimeError> {
        let r = &self.program;
        let found = self.refusal.get_or_init(|| {
            if let Some(bad) = crate::resolve::private_uses(r).first() {
                return Some((format!("{} (E0603)", bad.message(r)), bad.location.clone()));
            }
            crate::resolve::implicit_reexports(r).first().map(|bad| {
                (
                    format!(
                        "{}: add `{}` to the module (WJ0194)",
                        bad.message(r),
                        bad.line(r)
                    ),
                    bad.location.clone(),
                )
            })
        });
        found
            .as_ref()
            .map(|(message, at)| super::project::semantic_at(message.clone(), at.as_ref()))
    }
}

impl std::ops::Deref for Resolved {
    type Target = ResolvedProgram<'static>;
    fn deref(&self) -> &Self::Target {
        &self.program
    }
}

/// Everything the resolver's result depends on: each file's module path, file and shared parse (by address: the parses
/// are shared, so the address names the content), the dependency names, the program's own name and its root kind.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct ResolveKey {
    pub files: Vec<(Vec<String>, std::path::PathBuf, usize)>,
    pub dep_names: Vec<String>,
    pub rust_crates: Vec<String>,
    pub own: Option<String>,
    pub script_root: bool,
}

// The resolved program is shared between the interpreter threads of a run: it must stay immutable and `Sync` (a lookup
// mode lives in the `Guard` of the call, not in the program).
const _: fn() = || {
    fn shared<T: Send + Sync>() {}
    shared::<Resolved>();
    shared::<ParseShare>();
};
