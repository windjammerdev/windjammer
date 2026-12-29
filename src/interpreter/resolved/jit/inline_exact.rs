//! Which step calls machine code inlines by default (counter `stepinline`): the ones whose fast copy can leave only
//! before the call has changed anything.
//!
//! `inline_step.rs` lowers a call statement of a loop into the loop's unit. An exit inside the inlined call resumes the
//! closure engine at the call statement, which runs the whole call again: exact while the call has committed nothing,
//! and not possible afterwards. The debug switch `WJ_JIT_INLINE_STEP` inlines every call it can lower and lets a late
//! exit fail the run loudly. Here, without the switch, an inlining is kept only when no such exit exists:
//!
//! 1. A statement of the callee that can change what the program sees is a commit (`note_commit`, the rule that sets
//!    the `dirty` flag). Every place that can leave machine code from inside the call is a use of an exit
//!    (`exact_use`: `new_exit` and every later branch of `bail_if` to the same exit).
//! 2. A commit can run before a use only when it is lowered before it (lowering order is the source order) or when
//!    both are in one loop of the callee (its back edge). Loops are the ones `loop_versioned` lowers; a `for` loop's
//!    bounds count as inside it. A use with no such commit always finds the call's state unchanged. A use with one makes
//!    the lowering inexact, whatever its condition: the unit is then lowered again with the call left to the closures.
//! 3. The stop poll (`--timeout`) and the debug builds' bounds oracle end the run with an error and resume nothing, so
//!    they are not uses, and their exits are not poisoned (`exact_final`).
//! 4. Which checks are left inside the call is decided by the proofs that remove them: row bounds (`bounds_elide.rs`),
//!    counters' overflow (`ovf_elide.rs`), f32 fields read at their own type (`rowpack.rs`). They hold only in the fast
//!    copy of a versioned loop, so the call is inlined there and the slow copy runs it through the closure engine's own
//!    call site (`rt::call_unit`), as does a unit whose rows cannot be packed.
//!
//! The `dirty` flag and its poisoned exits stay in the unit: an exit this rule misjudged fails the run loudly, it never
//! runs part of a call twice. Test-only mutants (debug builds): `exactorder` (a commit before a use does not count),
//! `exactloop` (one in the same loop does not count). `nofast-stepinline` turns it off.

use super::kinds::mutant;
use super::lower::{Lo, Mode};

/// Which step calls a lowering may inline.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Steps {
    /// None: a call statement runs in the closures.
    Off,
    /// The ones no exit can leave after a commit, in a fast copy (the default).
    Exact,
    /// Every one that lowers (`WJ_JIT_INLINE_STEP`).
    All,
}

/// Where a commit or a use of an exit was lowered: its place in the lowering order and the callee loops around it.
struct At {
    order: usize,
    loops: Vec<usize>,
    /// The source line of the statement (`WJ_JIT_DEBUG` only).
    line: usize,
}

#[derive(Default)]
pub(super) struct Exact {
    /// Lowerings so far of commits, uses and loops (an order and a name for each loop).
    next: usize,
    loops: Vec<usize>,
    commits: Vec<At>,
    /// A use a commit can precede.
    inexact: bool,
    uses: Vec<At>,
}

impl Exact {
    fn at(&mut self, line: usize) -> At {
        self.next += 1;
        At {
            order: self.next,
            loops: self.loops.clone(),
            line,
        }
    }
}

impl Lo<'_, '_> {
    /// May the step call being lowered be inlined here? In a fast copy, where the checks are gone, and while pass A
    /// looks for the loops to version.
    pub(super) fn step_here(&self) -> bool {
        match self.steps {
            Steps::Off => false,
            Steps::Exact => matches!(self.mode, Mode::Analyze | Mode::Fast),
            Steps::All => true,
        }
    }

    /// An inlined call begins: nothing of an earlier one can precede its uses (each call resumes at its own statement).
    pub(super) fn exact_begin(&mut self) {
        self.exact.loops.clear();
        self.exact.commits.clear();
        self.exact.uses.clear();
    }

    /// The inlined call ends: is one of its uses reached after a commit (2)?
    pub(super) fn exact_end(&mut self) {
        let (order, looped) = (
            !mutant(self.it, "exactorder"),
            !mutant(self.it, "exactloop"),
        );
        let e = &self.exact;
        let late = e.uses.iter().find(|u| {
            e.commits.iter().any(|c| {
                (order && c.order < u.order)
                    || (looped && c.loops.iter().any(|l| u.loops.contains(l)))
            })
        });
        let Some(line) = late.map(|u| u.line) else {
            return;
        };
        if self.it.jit_debug && self.steps == Steps::Exact && self.mode != Mode::Analyze {
            eprintln!(
                "[jit] step call not inlined: line {line} can leave it after it changed state"
            );
        }
        self.exact.inexact = true;
    }

    /// The line of the statement being lowered (`WJ_JIT_DEBUG` only).
    fn exact_line(&self) -> usize {
        match self.it.jit_debug {
            true => self
                .path
                .last()
                .and_then(|l| l.list.get(l.idx).copied())
                .and_then(crate::interpreter::resolved::osr::loc)
                .map_or(0, |l| l.line),
            false => 0,
        }
    }

    /// A statement of the inlined call that can change what the program sees was lowered.
    pub(super) fn exact_commit(&mut self) {
        let at = self.exact.at(0);
        self.exact.commits.push(at);
    }

    /// Machine code can leave the inlined call here and resume at the call statement.
    pub(super) fn exact_use(&mut self) {
        if self.inl.is_some() {
            let line = self.exact_line();
            let at = self.exact.at(line);
            self.exact.uses.push(at);
        }
    }

    /// The exit just made ends the run with the error already raised (3): it is no use and needs no resumption.
    pub(super) fn exact_final(&mut self) {
        if self.inl.is_some() {
            self.exact.uses.pop();
            self.exit_dirty.remove(&(self.exits.len() - 1));
        }
    }

    /// A loop inside an inlined call begins; `exact_unloop` ends it.
    pub(super) fn exact_loop(&mut self) {
        let at = self.exact.at(0);
        self.exact.loops.push(at.order);
    }

    pub(super) fn exact_unloop(&mut self) {
        self.exact.loops.pop();
    }

    /// Did an inlined call keep an exit that a commit can precede?
    pub(super) fn inexact(&self) -> bool {
        self.steps == Steps::Exact && self.exact.inexact
    }
}
