//! Which closures share a variable with the function around them (CLOS-SHARE).
//!
//! A closure works on the variables it names, not on copies: the function sees what the closure writes, and the closure
//! sees what the function writes later. Rust's `move` gives the closure a value of its own, so it keeps that meaning only
//! for a variable neither side writes while the other may still use it. This is a scope-aware walk over one function body
//! in the order it runs; a loop body, and the body of a closure around the closure in question, may run again.
//! Overestimating is safe: a closure that shares borrows, and rustc refuses the program where a borrow cannot work.
//!
//! The one exception is a closure handed to a new thread: it has its own copy of what it names, in every engine.

use super::CodeGenerator;
use crate::analyzer::{starts_a_thread, OwnershipMode};
use crate::parser::{Expression, Pattern, Statement, UnaryOp};
use std::collections::BTreeMap;

/// A variable, by the regions (loop and closure bodies) around its declaration.
struct Var {
    regions: Vec<usize>,
}

struct Use {
    var: usize,
    at: usize,
    write: bool,
    regions: Vec<usize>,
}

/// The names one block declares. `own_copies`: the body of a thread's closure, where a name from outside is a new variable.
struct Scope {
    names: BTreeMap<String, usize>,
    own_copies: bool,
    regions: usize,
}

/// Where the closure in question is: its first and last use, the regions around it and its own.
struct Found {
    start: usize,
    end: usize,
    around: Vec<usize>,
    body: usize,
}

struct Walk<'w, 'ast> {
    closure: *const Expression<'ast>,
    /// The names a call writes: its receiver under a `&mut self` method, an argument at a formal the callee writes.
    written_by: &'w dyn Fn(&Expression<'ast>) -> Vec<String>,
    vars: Vec<Var>,
    uses: Vec<Use>,
    scopes: Vec<Scope>,
    regions: Vec<usize>,
    region_count: usize,
    clock: usize,
    /// Inside `defer`: it runs when the block ends, after everything written below it.
    deferred: bool,
    found: Option<Found>,
}

impl<'ast> Walk<'_, 'ast> {
    fn declare(&mut self, name: &str) {
        self.vars.push(Var {
            regions: self.regions.clone(),
        });
        let var = self.vars.len() - 1;
        if let Some(scope) = self.scopes.last_mut() {
            scope.names.insert(name.to_string(), var);
        }
    }

    fn declare_pattern(&mut self, pattern: &Pattern<'_>) {
        let mut names = Vec::new();
        crate::ir::liveness::pattern_names(pattern, &mut names);
        names.iter().for_each(|n| self.declare(n));
    }

    fn note(&mut self, var: usize, write: bool, regions: Vec<usize>) {
        self.clock += 1;
        let at = if self.deferred {
            usize::MAX
        } else {
            self.clock
        };
        self.uses.push(Use {
            var,
            at,
            write,
            regions,
        });
    }

    /// The variable `name` is in the innermost `depth` scopes; a thread's closure reads it once, into its own copy.
    fn variable(&mut self, name: &str, depth: usize) -> Option<usize> {
        for i in (0..depth).rev() {
            if let Some(&var) = self.scopes[i].names.get(name) {
                return Some(var);
            }
            if self.scopes[i].own_copies {
                let outside = self.scopes[i].regions;
                let original = self.variable(name, i)?;
                self.note(original, false, self.regions[..outside].to_vec());
                self.vars.push(Var {
                    regions: self.regions[..=outside].to_vec(),
                });
                let copy = self.vars.len() - 1;
                self.scopes[i].names.insert(name.to_string(), copy);
                return Some(copy);
            }
        }
        None
    }

    fn mention(&mut self, name: &str, write: bool) {
        if let Some(var) = self.variable(name, self.scopes.len()) {
            self.note(var, write, self.regions.clone());
        }
    }

    fn scoped(&mut self, own_copies: bool, f: impl FnOnce(&mut Self)) {
        self.scopes.push(Scope {
            names: BTreeMap::new(),
            own_copies,
            regions: self.regions.len(),
        });
        f(self);
        self.scopes.pop();
    }

    fn region(&mut self, own_copies: bool, f: impl FnOnce(&mut Self)) {
        self.scoped(own_copies, |w| {
            w.region_count += 1;
            w.regions.push(w.region_count);
            f(w);
            w.regions.pop();
        });
    }

    fn block(&mut self, stmts: &[&Statement<'ast>]) {
        self.scoped(false, |w| stmts.iter().for_each(|s| w.stmt(s)));
    }

    fn stmt(&mut self, s: &Statement<'ast>) {
        match s {
            Statement::Let {
                pattern,
                value,
                else_block,
                ..
            } => {
                self.expr(value);
                if let Some(b) = else_block {
                    self.block(b);
                }
                self.declare_pattern(pattern);
            }
            Statement::Const { name, value, .. } | Statement::Static { name, value, .. } => {
                self.expr(value);
                self.declare(name);
            }
            Statement::Assignment { target, value, .. } => {
                self.expr(value);
                self.expr(target);
                if let Some(name) = root_name(target) {
                    self.mention(name, true);
                }
            }
            Statement::Return { value, .. } | Statement::Break { value, .. } => {
                if let Some(v) = value {
                    self.expr(v);
                }
            }
            Statement::Expression { expr, .. } => self.expr(expr),
            Statement::If {
                condition,
                then_block,
                else_block,
                ..
            } => {
                self.expr(condition);
                self.block(then_block);
                if let Some(b) = else_block {
                    self.block(b);
                }
            }
            Statement::Match { value, arms, .. } => {
                self.expr(value);
                for arm in arms {
                    self.scoped(false, |w| {
                        w.declare_pattern(&arm.pattern);
                        if let Some(guard) = arm.guard {
                            w.expr(guard);
                        }
                        w.expr(arm.body);
                    });
                }
            }
            Statement::For {
                pattern,
                iterable,
                body,
                ..
            } => {
                self.expr(iterable);
                self.region(false, |w| {
                    w.declare_pattern(pattern);
                    w.block(body);
                });
            }
            Statement::While {
                condition, body, ..
            } => self.region(false, |w| {
                w.expr(condition);
                w.block(body);
            }),
            Statement::Loop { body, .. } => self.region(false, |w| w.block(body)),
            Statement::Defer { statement, .. } => {
                let outer = std::mem::replace(&mut self.deferred, true);
                self.stmt(statement);
                self.deferred = outer;
            }
            Statement::Continue { .. } | Statement::Use { .. } => {}
        }
    }

    fn closure(&mut self, parameters: &[String], body: &Expression<'ast>, own_copies: bool) {
        let (start, around, own) = (self.clock, self.regions.clone(), self.region_count + 1);
        self.region(own_copies, |w| {
            crate::ir::liveness::closure_param_names(parameters)
                .iter()
                .for_each(|n| w.declare(n));
            w.expr(body);
        });
        if std::ptr::eq(body, self.closure) {
            self.found = Some(Found {
                start,
                end: self.clock,
                around,
                body: own,
            });
        }
    }

    fn arguments(
        &mut self,
        call: &Expression<'ast>,
        arguments: &[(Option<String>, &'ast Expression<'ast>)],
    ) {
        let on_a_thread = starts_a_thread(call) && !self.calls_a_variable(call);
        for (_, a) in arguments {
            match a {
                Expression::Closure {
                    parameters, body, ..
                } => self.closure(parameters, body, on_a_thread),
                _ => self.expr(a),
            }
        }
        (self.written_by)(call)
            .iter()
            .for_each(|n| self.mention(n, true));
    }

    /// `scope.spawn(..)` on a value: the closure runs while the scope is open and shares what it names.
    fn calls_a_variable(&mut self, call: &Expression<'ast>) -> bool {
        let Expression::MethodCall { object, .. } = call else {
            return false;
        };
        root_name(object).is_none_or(|n| self.scopes.iter().any(|s| s.names.contains_key(n)))
    }

    fn expr(&mut self, e: &Expression<'ast>) {
        match e {
            Expression::Identifier { name, .. } => self.mention(name, false),
            Expression::Literal { .. } => {}
            Expression::Closure {
                parameters, body, ..
            } => self.closure(parameters, body, false),
            Expression::Block { statements, .. } => self.block(statements),
            Expression::Call {
                function,
                arguments,
                ..
            } => {
                self.expr(function);
                self.arguments(e, arguments);
            }
            Expression::MethodCall {
                object, arguments, ..
            } => {
                self.expr(object);
                self.arguments(e, arguments);
            }
            Expression::Binary {
                left: a, right: b, ..
            }
            | Expression::Range {
                start: a, end: b, ..
            }
            | Expression::Index {
                object: a,
                index: b,
                ..
            } => {
                self.expr(a);
                self.expr(b);
            }
            // whoever gets `&mut n` may write `n`
            Expression::Unary {
                op: UnaryOp::MutRef,
                operand,
                ..
            } => {
                self.expr(operand);
                if let Some(name) = root_name(operand) {
                    self.mention(name, true);
                }
            }
            Expression::Unary { operand: x, .. }
            | Expression::FieldAccess { object: x, .. }
            | Expression::Cast { expr: x, .. }
            | Expression::TryOp { expr: x, .. }
            | Expression::Await { expr: x, .. }
            | Expression::Scope { body: x, .. } => self.expr(x),
            // a task works on its own copies (WJ0192 refuses a write to the original)
            Expression::AsyncCall { expr, .. } | Expression::SpawnCall { expr, .. } => {
                self.region(true, |w| w.expr(expr))
            }
            Expression::StructLiteral { fields, .. } => {
                fields.iter().for_each(|(_, f)| self.expr(f))
            }
            Expression::MapLiteral { pairs, .. } => pairs.iter().for_each(|(k, v)| {
                self.expr(k);
                self.expr(v);
            }),
            Expression::Tuple { elements: xs, .. }
            | Expression::Array { elements: xs, .. }
            | Expression::MacroInvocation { args: xs, .. } => {
                xs.iter().for_each(|x| self.expr(x));
            }
            Expression::Select { arms, .. } => {
                for a in arms {
                    if let Some(s) = a.source {
                        self.expr(s);
                    }
                    self.scoped(false, |w| {
                        w.declare_pattern(&a.pattern);
                        w.expr(a.body);
                    });
                }
            }
        }
    }

    /// Whether a value of its own would tell the closure and the function apart, for some variable the closure names.
    fn shares(&self) -> bool {
        let Some(c) = &self.found else { return false };
        let inside = |u: &Use| u.regions.contains(&c.body);
        let named = |v: usize| {
            !self.vars[v].regions.contains(&c.body)
                && self.uses.iter().any(|u| u.var == v && inside(u))
        };
        // A region around the closure that the variable outlives runs again with the same variable.
        let again = |u: &Use| {
            c.around
                .iter()
                .any(|r| !self.vars[u.var].regions.contains(r) && u.regions.contains(r))
        };
        // Another closure, made before this one, may run after it.
        let in_another = |u: &Use| {
            u.at <= c.start
                && u.regions.len() > self.vars[u.var].regions.len()
                && u.regions.iter().any(|r| !c.around.contains(r))
        };
        let later = |u: &Use| again(u) || (!inside(u) && (u.at > c.end || in_another(u)));
        (0..self.vars.len()).filter(|&v| named(v)).any(|v| {
            let of_it = || self.uses.iter().filter(move |u| u.var == v);
            let writes = of_it().any(|u| u.write && inside(u));
            of_it().any(|u| {
                later(u) && ((writes && (u.write || !inside(u))) || (u.write && !inside(u)))
            }) || (writes && of_it().any(|u| inside(u) && again(u)))
        })
    }
}

/// The variable a place belongs to (`p.at[i].x` -> `p`).
fn root_name<'e>(e: &'e Expression<'_>) -> Option<&'e str> {
    match e {
        Expression::Identifier { name, .. } => Some(name),
        Expression::FieldAccess { object, .. } | Expression::Index { object, .. } => {
            root_name(object)
        }
        Expression::Unary { operand, .. } => root_name(operand),
        _ => None,
    }
}

impl<'ast> CodeGenerator<'ast> {
    /// The closure with this body and the function being generated use one variable that one of them writes: a `move` closure
    /// would work on a copy, and the write would be lost without a word.
    pub(in crate::codegen::rust) fn closure_shares_a_written_variable(
        &self,
        body: &Expression<'ast>,
    ) -> bool {
        let function = if self.full_function_body_snapshot.is_empty() {
            &self.current_function_body
        } else {
            &self.full_function_body_snapshot
        };
        let mut walk = Walk {
            closure: body,
            written_by: &|call| self.names_written_by_call(call),
            vars: Vec::new(),
            uses: Vec::new(),
            scopes: Vec::new(),
            regions: Vec::new(),
            region_count: 0,
            clock: 0,
            deferred: false,
            found: None,
        };
        walk.scoped(false, |w| {
            self.current_function_params
                .iter()
                .for_each(|p| w.declare(&p.name));
            w.block(function);
        });
        walk.shares()
    }

    /// The variables a call changes, by the callee's declaration: the receiver of a `&mut self` method, and each argument at
    /// a formal the callee writes. A method on a value of unknown type counts as one that writes it.
    fn names_written_by_call(&self, call: &Expression<'ast>) -> Vec<String> {
        let mut written = Vec::new();
        let (callee, arguments) = match call {
            Expression::MethodCall {
                object,
                method,
                arguments,
                ..
            } => {
                let receiver = self
                    .infer_expression_type(object)
                    .as_ref()
                    .and_then(Self::type_to_name);
                let receiver = receiver.map(|r| r.split('<').next().unwrap_or(&r).to_string());
                if receiver.is_none()
                    || crate::analyzer::stdlib_method_traits::method_mutates_receiver_qualified(
                        method,
                        receiver.as_deref(),
                        &self.signature_registry,
                    )
                {
                    written.extend(root_name(object).map(str::to_string));
                }
                let count = arguments.len();
                let callee = receiver.and_then(|r| {
                    self.resolve_call_signature_with_global(
                        &format!("{r}::{method}"),
                        Some(&r),
                        count,
                    )
                });
                (callee, arguments)
            }
            Expression::Call {
                function,
                arguments,
                ..
            } => {
                let name = super::ast_utilities::extract_function_name(function);
                let callee = self.resolve_bare_free_call_signature(&name, arguments.len());
                (callee, arguments)
            }
            _ => return written,
        };
        if let Some(callee) = callee {
            for (i, (_, a)) in arguments.iter().enumerate() {
                if callee.sig.param_ownership_for_arg(i) == Some(&OwnershipMode::MutBorrowed) {
                    written.extend(root_name(a).map(str::to_string));
                }
            }
        }
        written
    }
}
