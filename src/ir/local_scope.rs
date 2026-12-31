//! The local-scope rule for a plain call `f(..)`: when a binding of the function the call is in (a parameter, a
//! `let`, a `for` or `match` pattern, a closure parameter) names `f` where the call stands, the call calls that
//! binding, and no registered function of that name. The IR applies this rule while it builds constraints
//! (`resolve_free_callee_signature` checks its parameter and lexical scopes); passes that read the AST before the IR
//! ask [`LocalCallees`], which walks the same lexical scopes, so every pass resolves a shadowed name the same way.

use super::numeric_defaults::node_id;
use crate::parser::ast::core::{Expression, Pattern, Statement};
use crate::parser::FunctionDecl;
use std::collections::HashSet;

/// The names a pattern binds: `x`, `mut x`, `(a, b)`, `Some(x)`, `Point { x, y }`, `a | b`.
pub fn pattern_names(p: &Pattern<'_>, out: &mut Vec<String>) {
    use crate::parser::ast::core::EnumPatternBinding as B;
    match p {
        Pattern::Identifier(n) | Pattern::MutBinding(n) | Pattern::Ref(n) | Pattern::RefMut(n) => {
            out.push(n.clone())
        }
        Pattern::Tuple(ps) | Pattern::Or(ps) => ps.iter().for_each(|p| pattern_names(p, out)),
        Pattern::Reference(p) => pattern_names(p, out),
        Pattern::EnumVariant(_, b) => match b {
            B::Single(n) => out.push(n.clone()),
            B::Tuple(ps) => ps.iter().for_each(|p| pattern_names(p, out)),
            B::Struct(fs, _) => fs.iter().for_each(|(_, p)| pattern_names(p, out)),
            B::None | B::Wildcard => {}
        },
        Pattern::Wildcard | Pattern::Literal(_) | Pattern::Range { .. } => {}
    }
}

/// Names bound by a closure parameter as written: `x`, `x: int`, `(k, v)`, `mut acc`.
pub fn closure_param_names(p: &str) -> Vec<String> {
    let pattern = p.split(':').next().unwrap_or(p);
    pattern
        .split(|ch: char| !(ch.is_alphanumeric() || ch == '_'))
        .filter(|n| !n.is_empty() && *n != "mut" && *n != "_")
        .map(String::from)
        .collect()
}

/// The plain calls `f(..)` of one function body (by [`node_id`] of the call) whose callee `f` is a local binding
/// where the call stands. Scopes follow the IR's: parameters at entry; a `let` binds after its value; blocks, `if`
/// and `else` branches, loop bodies, `for` patterns, `match` arms (pattern and guard) and closures each open a scope.
#[derive(Debug, Default, Clone)]
pub struct LocalCallees {
    calls: HashSet<usize>,
}

impl LocalCallees {
    /// The local callees of `decl`'s body, with its parameters bound.
    pub fn of_function(decl: &FunctionDecl<'_>) -> Self {
        let mut w = Walker::default();
        w.scopes.push(HashSet::new());
        for p in &decl.parameters {
            match &p.pattern {
                Some(pattern) => w.bind_pattern(pattern),
                None => w.bind(p.name.clone()),
            }
        }
        w.stmts(&decl.body);
        LocalCallees { calls: w.calls }
    }

    /// Whether `call` (an `Expression::Call` of the walked body) calls a local binding.
    pub fn calls_local(&self, call: &Expression<'_>) -> bool {
        self.calls.contains(&node_id(call))
    }
}

#[derive(Default)]
struct Walker {
    scopes: Vec<HashSet<String>>,
    calls: HashSet<usize>,
}

impl Walker {
    fn bound(&self, name: &str) -> bool {
        self.scopes.iter().any(|s| s.contains(name))
    }

    fn bind(&mut self, name: String) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name);
        }
    }

    fn bind_pattern(&mut self, p: &Pattern<'_>) {
        let mut names = Vec::new();
        pattern_names(p, &mut names);
        for n in names {
            self.bind(n);
        }
    }

    fn scoped(&mut self, f: impl FnOnce(&mut Self)) {
        self.scopes.push(HashSet::new());
        f(self);
        self.scopes.pop();
    }

    fn block(&mut self, stmts: &[&Statement<'_>]) {
        self.scoped(|w| w.stmts(stmts));
    }

    fn stmts(&mut self, stmts: &[&Statement<'_>]) {
        for s in stmts {
            self.stmt(s);
        }
    }

    fn stmt(&mut self, s: &Statement<'_>) {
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
                self.bind_pattern(pattern);
            }
            Statement::Const { name, value, .. } | Statement::Static { name, value, .. } => {
                self.expr(value);
                self.bind(name.clone());
            }
            Statement::Assignment { target, value, .. } => {
                self.expr(target);
                self.expr(value);
            }
            Statement::Expression { expr, .. }
            | Statement::Return {
                value: Some(expr), ..
            }
            | Statement::Break {
                value: Some(expr), ..
            } => self.expr(expr),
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
            Statement::While {
                condition, body, ..
            } => {
                self.expr(condition);
                self.block(body);
            }
            Statement::Loop { body, .. } => self.block(body),
            Statement::For {
                pattern,
                iterable,
                body,
                ..
            } => {
                self.expr(iterable);
                self.scoped(|w| {
                    w.bind_pattern(pattern);
                    w.stmts(body);
                });
            }
            Statement::Match { value, arms, .. } => {
                self.expr(value);
                for arm in arms {
                    self.scoped(|w| {
                        w.bind_pattern(&arm.pattern);
                        if let Some(guard) = arm.guard {
                            w.expr(guard);
                        }
                        w.expr(arm.body);
                    });
                }
            }
            Statement::Defer { statement, .. } => self.stmt(statement),
            _ => {}
        }
    }

    fn expr(&mut self, e: &Expression<'_>) {
        match e {
            Expression::Call {
                function,
                arguments,
                ..
            } => {
                if let Expression::Identifier { name, .. } = &**function {
                    if !name.contains("::") && self.bound(name) {
                        self.calls.insert(node_id(e));
                    }
                }
                self.expr(function);
                for (_, a) in arguments {
                    self.expr(a);
                }
            }
            Expression::MethodCall {
                object, arguments, ..
            } => {
                self.expr(object);
                for (_, a) in arguments {
                    self.expr(a);
                }
            }
            Expression::Closure {
                parameters, body, ..
            } => self.scoped(|w| {
                for p in parameters {
                    for n in closure_param_names(p) {
                        w.bind(n);
                    }
                }
                w.expr(body);
            }),
            Expression::Block { statements, .. } => self.block(statements),
            Expression::Binary { left, right, .. } => {
                self.expr(left);
                self.expr(right);
            }
            Expression::Range { start, end, .. } => {
                self.expr(start);
                self.expr(end);
            }
            Expression::Index { object, index, .. } => {
                self.expr(object);
                self.expr(index);
            }
            Expression::Unary { operand: inner, .. }
            | Expression::FieldAccess { object: inner, .. }
            | Expression::Cast { expr: inner, .. }
            | Expression::TryOp { expr: inner, .. }
            | Expression::Await { expr: inner, .. }
            | Expression::AsyncCall { expr: inner, .. }
            | Expression::SpawnCall { expr: inner, .. }
            | Expression::Scope { body: inner, .. } => self.expr(inner),
            Expression::Tuple { elements, .. } | Expression::Array { elements, .. } => {
                for x in elements {
                    self.expr(x);
                }
            }
            Expression::MacroInvocation { args, .. } => {
                for x in args {
                    self.expr(x);
                }
            }
            Expression::StructLiteral { fields, .. } => {
                for (_, x) in fields {
                    self.expr(x);
                }
            }
            Expression::MapLiteral { pairs, .. } => {
                for (k, v) in pairs {
                    self.expr(k);
                    self.expr(v);
                }
            }
            Expression::Select { arms, .. } => {
                for arm in arms {
                    if let Some(source) = arm.source {
                        self.expr(source);
                    }
                    self.scoped(|w| {
                        w.bind_pattern(&arm.pattern);
                        w.expr(arm.body);
                    });
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::closure_param_names;

    #[test]
    fn closure_parameters_bind_their_pattern_names() {
        assert_eq!(closure_param_names("x: int"), vec!["x"]);
        assert_eq!(closure_param_names("(k, v)"), vec!["k", "v"]);
        assert_eq!(closure_param_names("mut acc"), vec!["acc"]);
    }
}
