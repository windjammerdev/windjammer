//! W0011 (ADR-0015 #4): a function that declares a return type must end in a value on every path.
//!
//! Windjammer uses an implicit final expression, so the classic mistakes are a body whose last
//! statement is not a value (`let`, assignment, loop, `if` without `else`, a `println(..)` call) or
//! a path that falls off the end. The analysis is conservative: it only reports when the last
//! statement is definitely not a value, so it never rejects a correct program.

use crate::intrinsics::Intrinsic;
use crate::parser::ast::core::{Expression, FunctionDecl, Item, Program, Statement};
use crate::parser::ast::types::Type;
use crate::resolve::{
    expand_use, resolve_program, Binding, ExprKey, Lookups, Ns, ParsedFile, Res, ResolvedProgram,
};
use crate::source_map::Location;
use std::cell::OnceCell;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissingValue {
    pub function: String,
    pub location: Option<Location>,
    pub reason: String,
}

fn declares_value(ret: &Option<Type>) -> bool {
    match ret {
        None => false,
        Some(Type::Tuple(v)) => !v.is_empty(),
        Some(Type::Custom(n)) => !matches!(n.as_str(), "()" | "Unit" | "unit" | "!" | "Never"),
        Some(_) => true,
    }
}

/// What the calls of the file name, resolved for the first function that ends in a call named like a built-in print.
struct Calls<'p> {
    program: &'p Program<'p>,
    resolved: OnceCell<ResolvedProgram<'p>>,
}

/// Where a function's body looks a name up: its module, and the imports its own text makes.
struct Scope<'s, 'p> {
    calls: &'s Calls<'p>,
    module: &'s [String],
    body: &'s [&'s Statement<'s>],
}

impl Scope<'_, '_> {
    /// Is `call`, written `name(..)`, a call of the built-in print of that name? Not when the program's own function, a
    /// parameter or a local, or something an import brings in, may be what the name means.
    fn is_built_in_print(&self, call: &Expression, name: &str) -> bool {
        Intrinsic::from_call_name(name).is_some_and(Intrinsic::is_print)
            && !self.body.iter().any(|s| imports(s, name))
            && self.names_built_in(call, name)
    }

    fn names_built_in(&self, call: &Expression, name: &str) -> bool {
        let resolved = self.calls.resolved.get_or_init(|| {
            resolve_program(&[ParsedFile::new(
                Vec::new(),
                Default::default(),
                self.calls.program,
            )])
        });
        let scopes = &Lookups::new(&resolved.collected);
        let key = ExprKey(call as *const Expression<'_> as usize);
        resolved
            .calls
            .iter()
            .any(|c| c.key == key && matches!(c.res, Res::Prim(_)))
            && scopes.module_at(self.module).is_some_and(|module| {
                !scopes.replaces_always_available(module, name, Ns::Value)
                    && !scopes.has_unseen_glob(module)
            })
    }
}

/// Can this `use` in a function body bind `name`?
fn imports(statement: &Statement, name: &str) -> bool {
    let Statement::Use { path, alias, .. } = statement else {
        return false;
    };
    expand_use(path, alias, false, &None)
        .iter()
        .any(|u| match &u.binding {
            Binding::Named(bound) => bound == name,
            Binding::Glob => true,
        })
}

/// `Some(reason)` when `block` definitely does not end in a value.
fn no_value(block: &[&Statement], scope: &Scope) -> Option<String> {
    let Some(last) = block.last() else {
        return Some("the body is empty".to_string());
    };
    match last {
        Statement::Let { .. } | Statement::Const { .. } | Statement::Static { .. } => {
            Some("the last statement is a `let`, not a value".to_string())
        }
        Statement::Assignment { .. } => {
            Some("the last statement is an assignment, which has no value".to_string())
        }
        Statement::For { .. } | Statement::While { .. } => {
            Some("the last statement is a loop that produces no value".to_string())
        }
        Statement::If {
            then_block,
            else_block,
            ..
        } => match else_block {
            None => Some(
                "the final `if` has no `else`, so the false path produces no value".to_string(),
            ),
            Some(e) => no_value(then_block, scope).or_else(|| no_value(e, scope)),
        },
        Statement::Expression { expr, .. } => unit_expression(expr, scope),
        Statement::Match { arms, .. } => arms.iter().find_map(|a| match a.body {
            Expression::Block { statements, .. } => no_value(statements, scope),
            other => unit_expression(other, scope),
        }),
        _ => None,
    }
}

/// Calls whose result is always `()`.
fn unit_expression(e: &Expression, scope: &Scope) -> Option<String> {
    if let Expression::Call { function, .. } = e {
        if let Expression::Identifier { name, .. } = function {
            if scope.is_built_in_print(e, name) {
                return Some(format!(
                    "the last expression is `{name}(..)`, which is `()`"
                ));
            }
        }
    }
    None
}

fn check_function(f: &FunctionDecl, calls: &Calls, module: &[String], out: &mut Vec<MissingValue>) {
    if f.is_extern || !declares_value(&f.return_type) || f.body.is_empty() {
        return;
    }
    let scope = Scope {
        calls,
        module,
        body: &f.body,
    };
    if let Some(reason) = no_value(&f.body, &scope) {
        let location = f.body.last().and_then(|s| s.location());
        out.push(MissingValue {
            function: f.name.clone(),
            location,
            reason,
        });
    }
}

fn check_item(item: &Item, calls: &Calls, module: &mut Vec<String>, out: &mut Vec<MissingValue>) {
    match item {
        Item::Function { decl, .. } => check_function(decl, calls, module, out),
        Item::Impl { block, .. } => block
            .functions
            .iter()
            .for_each(|f| check_function(f, calls, module, out)),
        Item::Mod { name, items, .. } => {
            module.push(name.clone());
            items.iter().for_each(|i| check_item(i, calls, module, out));
            module.pop();
        }
        _ => {}
    }
}

/// Every function that declares a return type but definitely ends without a value.
pub fn missing_values(program: &Program) -> Vec<MissingValue> {
    let mut out = Vec::new();
    let calls = Calls {
        program,
        resolved: OnceCell::new(),
    };
    program
        .items
        .iter()
        .for_each(|i| check_item(i, &calls, &mut Vec::new(), &mut out));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(src: &str) -> Vec<MissingValue> {
        let tokens = crate::lexer::Lexer::new(src).tokenize_with_locations();
        let mut p =
            crate::parser::Parser::new_with_source(tokens, "t.wj".to_string(), src.to_string());
        missing_values(&p.parse().unwrap())
    }

    #[test]
    fn last_let_is_reported() {
        let r = run("fn f(x: int) -> int {\n    let y = x + 1\n}\n");
        assert_eq!(r.len(), 1, "{r:?}");
        assert!(r[0].reason.contains("let"));
    }

    #[test]
    fn if_without_else_is_reported() {
        assert_eq!(
            run("fn f(x: int) -> int {\n    if x > 1 {\n        return 1\n    }\n}\n").len(),
            1
        );
    }

    #[test]
    fn println_last_is_reported() {
        assert_eq!(run("fn g() -> int {\n    println(\"hi\")\n}\n").len(), 1);
    }

    #[test]
    fn valid_shapes_are_accepted() {
        for src in [
            "fn f(x: int) -> int {\n    x + 1\n}\n",
            "fn f(x: int) -> int {\n    return x\n}\n",
            "fn f(x: int) -> int {\n    if x > 1 {\n        1\n    } else {\n        2\n    }\n}\n",
            "fn f(x: int) -> int {\n    match x {\n        1 => 10,\n        _ => 20,\n    }\n}\n",
            "fn f(x: int) -> int {\n    loop {\n        return x\n    }\n}\n",
            "fn f() {\n    let y = 1\n}\n",
            "fn f() -> int {\n    panic(\"no\")\n}\n",
        ] {
            assert!(run(src).is_empty(), "false positive for:\n{src}");
        }
    }
}
