//! Per-variable usage analysis that decides where clones go.

use super::{AutoCloneAnalysis, CloneReason, Usage, UsageKind};
use crate::parser::*;

impl AutoCloneAnalysis {
    /// Analyze usages of a single variable to determine where clones are needed.
    /// `statements` is the function body (for writeback detection: `map = f(map, …)`).
    pub(super) fn analyze_variable_usages(
        &mut self,
        var_name: &str,
        usages: &[Usage],
        statements: &[&Statement],
    ) {
        // Find the definition
        let definition = usages.iter().find(|u| u.kind == UsageKind::Definition);
        let definition_idx = definition.map(|u| u.statement_idx);
        let definition_is_loop_scoped = definition.is_some_and(|u| u.in_loop);

        // Field accesses (e.g., "config.paths"), method calls (e.g., "source.get_items()"),
        // and index expressions (e.g., "items[0]") don't have definitions.
        // They're valid if they contain a dot, parentheses, or square brackets.
        let is_complex_expr =
            var_name.contains('.') || var_name.contains('(') || var_name.contains('[');

        // A later `let name` / `for name in ..` rebinds the name: uses after it are not uses of the moved value.
        let rebound_between = |moved: usize, used: usize| {
            usages.iter().any(|d| {
                d.kind == UsageKind::Definition
                    && d.statement_idx > moved
                    && d.statement_idx <= used
            })
        };

        // Statement indices where `var = f(var, …)` restores ownership after the move.
        let writeback_idxs = Self::collect_direct_writeback_indices(statements, var_name);

        if definition_idx.is_none() && !is_complex_expr {
            // Parameters have no Definition in the body, but moves still need `.clone()`
            // when the parameter is used again later (e.g. `affected.push(changed_file)`
            // then `nodes[i].file_path == changed_file`), or inside loops.
            let moves: Vec<&Usage> = usages
                .iter()
                .filter(|u| u.is_move && u.kind != UsageKind::Definition)
                .collect();
            let total_uses: Vec<&Usage> = usages
                .iter()
                .filter(|u| u.kind != UsageKind::Definition)
                .collect();
            for move_usage in &moves {
                if writeback_idxs.contains(&move_usage.statement_idx) {
                    continue;
                }
                let has_later_use = total_uses.iter().any(|u| {
                    move_usage.has_reachable_later_use(u)
                        && !rebound_between(move_usage.statement_idx, u.statement_idx)
                });
                let same_stmt_read_after_move = total_uses.iter().any(|u| {
                    u.statement_idx == move_usage.statement_idx
                        && u.kind == UsageKind::Read
                        && !u.is_projection_parent
                        && move_usage.kind == UsageKind::Move
                });
                let same_stmt_moves = moves
                    .iter()
                    .filter(|m| m.statement_idx == move_usage.statement_idx)
                    .count();
                let same_stmt_exclusive_arm_moves = moves
                    .iter()
                    .filter(|m| {
                        m.statement_idx == move_usage.statement_idx && m.in_exclusive_match_arm
                    })
                    .count();
                // Exclusive Match arms each move `rx` once — not a multi-move conflict (P3.332).
                let multi_move_conflict =
                    same_stmt_moves > 1 && same_stmt_exclusive_arm_moves != same_stmt_moves;
                if has_later_use
                    || same_stmt_read_after_move
                    || multi_move_conflict
                    || (move_usage.in_loop && !move_usage.in_diverging_early_return)
                {
                    self.clone_sites.insert(
                        (var_name.to_string(), move_usage.statement_idx),
                        CloneReason::MovedButUsedLater,
                    );
                }
            }
            return;
        }

        // Find all moves
        let moves: Vec<&Usage> = usages
            .iter()
            .filter(|u| u.is_move && u.kind != UsageKind::Definition)
            .collect();

        if moves.is_empty() {
            // No moves, no clones needed
            return;
        }

        // For each move, check if it needs cloning:
        // 1. There are later usages after this move
        // 2. Multiple moves in the same statement
        // 3. The move is inside a loop (loop may execute again, consuming the value twice)
        let total_uses: Vec<&Usage> = usages
            .iter()
            .filter(|u| u.kind != UsageKind::Definition)
            .collect();

        for move_usage in &moves {
            // `map = f(map, …)` moves then restores — do not clone at the writeback site.
            if writeback_idxs.contains(&move_usage.statement_idx) {
                continue;
            }

            let has_later_use = total_uses.iter().any(|u| {
                move_usage.has_reachable_later_use(u)
                    && !rebound_between(move_usage.statement_idx, u.statement_idx)
            });

            // Same statement: `visit_cycle(doc, doc.root_id, ...)` moves `doc` then reads
            // `doc.root_id` — clone the move site so the field access still compiles.
            let same_stmt_read_after_move = total_uses.iter().any(|u| {
                u.statement_idx == move_usage.statement_idx
                    && u.kind == UsageKind::Read
                    && !u.is_projection_parent
                    && move_usage.kind == UsageKind::Move
            });

            let same_stmt_moves = moves
                .iter()
                .filter(|m| m.statement_idx == move_usage.statement_idx)
                .count();
            let same_stmt_exclusive_arm_moves = moves
                .iter()
                .filter(|m| m.statement_idx == move_usage.statement_idx && m.in_exclusive_match_arm)
                .count();
            let multi_move_conflict =
                same_stmt_moves > 1 && same_stmt_exclusive_arm_moves != same_stmt_moves;

            // Moves inside loops need clone when the variable is captured from
            // an outer scope (each iteration re-uses the same binding). But
            // loop-scoped variables (for-loop pattern vars, let bindings inside
            // the body) get fresh bindings each iteration — no clone needed.
            // Function-exiting `return` inside a loop does not re-enter.
            let loop_capture_needs_clone = move_usage.in_loop
                && !definition_is_loop_scoped
                && !move_usage.in_diverging_early_return;
            let needs_clone = has_later_use
                || same_stmt_read_after_move
                || multi_move_conflict
                || loop_capture_needs_clone;

            if needs_clone {
                self.clone_sites.insert(
                    (var_name.to_string(), move_usage.statement_idx),
                    CloneReason::MovedButUsedLater,
                );
            }
        }
    }
}
