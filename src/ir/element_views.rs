//! CLONE-BORROWED-TO-OWNED for parts of a shared value (ADR-0017 `escapes` and `needs_copy`): a binding that names a
//! part of another value (the element a `for` hands out, a payload a `match` binds, an alias of either) shares that
//! value when the value outlives the binding: its root is a parameter the solver lent, it is read again later, or the
//! part was reached through an index or through a field of a field, which a loop never takes apart. Where such a binding
//! (or a field of it) is consumed as an owned value (returned, assigned, stored in a literal, the value of a branch), it
//! escapes the value it belongs to, so that use must observe an independent value: it needs a copy.
//!
//! The alternative reading of the rule, making the iterated value owned, would move the cost to every caller that keeps
//! the value (a copy of the whole collection for one element), so the parameter stays lent and the element is copied.
//!
//! Data only, keyed by AST node identity, with the root the part belongs to. A site says nothing about Copy types (a
//! copy of a number is the number) nor about a target's spelling. Arguments are not sites: the callee's formal decides
//! (OWN-CALL-FORMAL).

use super::numeric_defaults::node_id;
use crate::parser::ast::core::{EnumPatternBinding, Expression, Pattern, Statement};
use crate::parser::ast::operators::UnaryOp;
use crate::parser::Type;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// What the solver knows about one function when the escaping parts are looked for.
pub struct Facts<'f> {
    /// Parameters (and `self`) the solver lent: their value belongs to the caller.
    pub lent: &'f BTreeSet<String>,
    /// Bindings read again after each statement (`liveness::read_after`).
    pub read_after: &'f BTreeMap<usize, BTreeSet<String>>,
    /// The declared type of each call that is iterated, matched on or bound (`constraint_gen`): a reference in it is a
    /// part of the receiver (`v.iter()` hands out `&T`, `m.get(k)` an `Option<&V>`).
    pub call_types: &'f BTreeMap<usize, Type>,
    /// The function's result is an owned value, so its tail and every `return` consume theirs.
    pub returns_owned: bool,
}

/// A part consumed as an owned value.
#[derive(Debug, Clone, PartialEq)]
pub struct EscapingPart {
    /// The value the part belongs to.
    pub root: String,
    /// The part's type, when a call's declaration says it (`for (i, m) in v.iter().enumerate()`) and the part is used whole.
    pub declared: Option<Type>,
    /// A call's declaration says that the part is handed out by reference; a place says nothing about it.
    pub by_reference: bool,
}

/// A binding in scope, when it does not own its value.
#[derive(Clone)]
enum Held {
    /// The binding is a part of another value.
    Part(EscapingPart),
    /// The binding owns a value that holds parts of `root` (`let hit = m.get(k)`: an `Option` of one).
    HoldsParts(String),
}

impl Held {
    fn root(&self) -> &str {
        match self {
            Held::Part(EscapingPart { root, .. }) | Held::HoldsParts(root) => root,
        }
    }
}

/// Every use of a shared part (or of a field of it) as an owned value, by node.
pub fn escaping_parts(body: &[&Statement<'_>], facts: &Facts<'_>) -> BTreeMap<usize, EscapingPart> {
    let mut walk = Walk {
        facts,
        scopes: Vec::new(),
        out: BTreeMap::new(),
    };
    walk.block(body, facts.returns_owned);
    walk.out
}

struct Walk<'f> {
    facts: &'f Facts<'f>,
    /// Lexical scopes, innermost last. A name bound to an owned value is recorded too: it hides an outer part.
    scopes: Vec<HashMap<String, Option<Held>>>,
    out: BTreeMap<usize, EscapingPart>,
}

impl Walk<'_> {
    fn binding(&self, name: &str) -> Option<&Option<Held>> {
        self.scopes.iter().rev().find_map(|s| s.get(name))
    }

    fn held(&self, name: &str) -> Option<&Held> {
        self.binding(name)?.as_ref()
    }

    fn bind(&mut self, name: &str, held: Option<Held>) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name.to_string(), held);
        }
    }

    /// Bind every name of `pattern`. `root`: the value it takes apart is shared; `ty`: that value's declared type, when
    /// the value is a call's result (then only the places declared as references are parts).
    fn bind_pattern(&mut self, pattern: &Pattern<'_>, root: Option<&str>, ty: Option<&Type>) {
        let part = || {
            root.filter(|_| ty.is_none_or(mentions_reference)).map(|r| {
                Held::Part(EscapingPart {
                    root: r.to_string(),
                    declared: ty.map(|t| peel(t).clone()),
                    by_reference: ty.is_some(),
                })
            })
        };
        match pattern {
            Pattern::Identifier(n) => {
                let held = match ty {
                    Some(t) if !is_reference(t) => {
                        part().map(|h| Held::HoldsParts(h.root().to_string()))
                    }
                    _ => part(),
                };
                self.bind(n, held);
            }
            Pattern::Ref(n) | Pattern::RefMut(n) => self.bind(n, part()),
            // `mut x` asks for a value of its own (ADR-0049).
            Pattern::MutBinding(n) => self.bind(n, None),
            Pattern::Reference(p) => self.bind_pattern(p, root, ty),
            Pattern::Or(ps) => ps.iter().for_each(|p| self.bind_pattern(p, root, ty)),
            Pattern::Tuple(ps) => {
                let slots = ty.and_then(|t| {
                    if let Type::Tuple(ts) = peel(t) {
                        Some(ts)
                    } else {
                        None
                    }
                });
                for (i, p) in ps.iter().enumerate() {
                    self.bind_pattern(p, root, slots.and_then(|ts| ts.get(i)).or(ty));
                }
            }
            Pattern::EnumVariant(_, binding) => {
                let payload = ty.map(|t| {
                    if let Type::Option(p) = peel(t) {
                        &**p
                    } else {
                        t
                    }
                });
                match binding {
                    EnumPatternBinding::Single(n) => {
                        self.bind_pattern(&Pattern::Identifier(n.clone()), root, payload)
                    }
                    EnumPatternBinding::Tuple(ps) => {
                        ps.iter().for_each(|p| self.bind_pattern(p, root, payload))
                    }
                    EnumPatternBinding::Struct(fs, _) => fs
                        .iter()
                        .for_each(|(_, p)| self.bind_pattern(p, root, payload)),
                    _ => {}
                }
            }
            Pattern::Wildcard | Pattern::Literal(_) | Pattern::Range { .. } => {}
        }
    }

    /// The root of a value that is shared where a loop, a `match` or a `let` takes it (apart). `again`: the bindings read
    /// while the value is taken apart or after it; a root that is not in it gives its value away.
    fn shared_root(&self, place: &Expression<'_>, again: &BTreeSet<String>) -> Option<String> {
        if let Expression::Unary {
            op: UnaryOp::Ref | UnaryOp::MutRef,
            operand,
            ..
        } = place
        {
            return path_root(operand).map(|(n, _)| self.origin(n));
        }
        let (name, depth) = path_root(place)?;
        let lent = match self.binding(name) {
            Some(held) => held.is_some(),
            None => self.facts.lent.contains(name),
        };
        (lent || depth > 1 || again.contains(name)).then(|| self.origin(name))
    }

    /// The outermost value a name belongs to (the root of the part it is, else itself).
    fn origin(&self, name: &str) -> String {
        self.held(name).map_or(name, Held::root).to_string()
    }

    /// Bindings read after `stmt`, or by the statements and expressions it runs once it has taken its value.
    fn read_again(&self, stmt: usize, inner: BTreeSet<String>) -> BTreeSet<String> {
        let mut names = inner;
        names.extend(
            self.facts
                .read_after
                .get(&stmt)
                .into_iter()
                .flatten()
                .cloned(),
        );
        names
    }

    /// Bind `pattern` against `value`: a place that is shared, or a call whose declared result holds references.
    fn bind_from(
        &mut self,
        pattern: &Pattern<'_>,
        value: &Expression<'_>,
        again: &BTreeSet<String>,
        item: bool,
    ) {
        if let Some(ty) = self.facts.call_types.get(&node_id(value)) {
            let ty = if item { item_type(ty) } else { Some(ty) };
            let root = call_root(value).map(|n| self.origin(n));
            // A result whose type is not known to hold a reference is the caller's own value.
            let root = root.filter(|_| ty.is_some());
            return self.bind_pattern(pattern, root.as_deref(), ty);
        }
        // `let hit = m.get(k)` then `match hit { Some(v) => .. }`: the parts it holds.
        let root = self.shared_root(value, again);
        self.bind_pattern(pattern, root.as_deref(), None)
    }

    fn block(&mut self, body: &[&Statement<'_>], value_tail: bool) {
        self.scopes.push(HashMap::new());
        for (i, s) in body.iter().enumerate() {
            self.stmt(s, value_tail && i + 1 == body.len());
        }
        self.scopes.pop();
    }

    fn stmt(&mut self, s: &Statement<'_>, is_tail: bool) {
        let id = s as *const Statement<'_> as *const () as usize;
        match s {
            Statement::Let {
                pattern,
                mutable,
                type_,
                value,
                else_block,
                ..
            } => {
                self.let_value(
                    pattern,
                    *mutable || type_.as_ref().is_some_and(|t| !mentions_reference(t)),
                    value,
                );
                if let Some(b) = else_block {
                    self.block(b, false);
                }
            }
            Statement::Const { value, .. } | Statement::Static { value, .. } => self.nested(value),
            Statement::Assignment {
                value,
                compound_op: None,
                ..
            } => self.value(value),
            Statement::Assignment { value, .. } => self.nested(value),
            Statement::Return { value: Some(v), .. } if self.facts.returns_owned => self.value(v),
            Statement::Return { value: Some(v), .. } => self.nested(v),
            Statement::Break { value: Some(v), .. } => self.value(v),
            Statement::Expression { expr, .. } if is_tail => self.value(expr),
            Statement::Expression { expr, .. } => self.nested(expr),
            Statement::If {
                condition,
                then_block,
                else_block,
                ..
            } => {
                self.nested(condition);
                self.block(then_block, is_tail);
                if let Some(b) = else_block {
                    self.block(b, is_tail);
                }
            }
            Statement::While {
                condition, body, ..
            } => {
                self.nested(condition);
                self.block(body, false);
            }
            Statement::Loop { body, .. } => self.block(body, false),
            Statement::For {
                pattern,
                iterable,
                body,
                ..
            } => {
                self.nested(iterable);
                let reads = body
                    .iter()
                    .flat_map(|s| super::liveness::reads_in(s))
                    .collect();
                let again = self.read_again(id, reads);
                self.scopes.push(HashMap::new());
                self.bind_from(pattern, iterable, &again, true);
                self.block(body, false);
                self.scopes.pop();
            }
            Statement::Match { value, arms, .. } => {
                self.nested(value);
                let mut reads = BTreeSet::new();
                for a in arms {
                    reads.extend(super::liveness::reads_of(a.body));
                    a.guard
                        .iter()
                        .for_each(|g| reads.extend(super::liveness::reads_of(g)));
                }
                let again = self.read_again(id, reads);
                for a in arms {
                    self.scopes.push(HashMap::new());
                    self.bind_from(&a.pattern, value, &again, false);
                    a.guard.iter().for_each(|g| self.nested(g));
                    match a.body {
                        Expression::Block { statements, .. } => self.block(statements, is_tail),
                        body if is_tail => self.value(body),
                        body => self.nested(body),
                    }
                    self.scopes.pop();
                }
            }
            Statement::Defer { statement, .. } => self.stmt(statement, false),
            Statement::Return { value: None, .. }
            | Statement::Break { value: None, .. }
            | Statement::Continue { .. }
            | Statement::Use { .. } => {}
        }
    }

    /// `let x = m`: another name of the part `m`. `let mut x = m` and `let x: Mark = m` (`own`) are values of their own,
    /// so `m` is copied into them.
    fn let_value(&mut self, pattern: &Pattern<'_>, own: bool, value: &Expression<'_>) {
        let own = own || matches!(pattern, Pattern::MutBinding(_));
        if own && path_root(value).is_some() {
            self.value(value);
            return self.bind_pattern(pattern, None, None);
        }
        self.nested(value);
        self.bind_from(pattern, value, &BTreeSet::new(), false);
    }

    /// `e` is consumed as an owned value.
    fn value(&mut self, e: &Expression<'_>) {
        match e {
            Expression::Identifier { name, .. } => {
                if let Some(Held::Part(part)) = self.held(name) {
                    self.out.insert(node_id(e), part.clone());
                }
            }
            Expression::FieldAccess { .. } => match field_path_root(e).and_then(|n| self.held(n)) {
                Some(Held::Part(part)) => {
                    self.out.insert(
                        node_id(e),
                        EscapingPart {
                            declared: None,
                            ..part.clone()
                        },
                    );
                }
                _ => self.nested(e),
            },
            Expression::Block { statements, .. } => self.block(statements, true),
            Expression::StructLiteral { fields, .. } => {
                fields.iter().for_each(|(_, f)| self.value(f))
            }
            Expression::Tuple { elements, .. } | Expression::Array { elements, .. } => {
                elements.iter().for_each(|x| self.value(x))
            }
            _ => self.nested(e),
        }
    }

    /// Owned positions inside an expression that is not itself one (`Some(Row { a: m })`).
    fn nested(&mut self, e: &Expression<'_>) {
        match e {
            Expression::StructLiteral { .. }
            | Expression::Tuple { .. }
            | Expression::Array { .. }
            | Expression::Block { .. } => self.value(e),
            Expression::Call { arguments, .. } => {
                arguments.iter().for_each(|(_, a)| self.nested(a))
            }
            Expression::MethodCall {
                object, arguments, ..
            } => {
                self.nested(object);
                arguments.iter().for_each(|(_, a)| self.nested(a));
            }
            Expression::TryOp { expr, .. }
            | Expression::Cast { expr, .. }
            | Expression::Unary { operand: expr, .. } => self.nested(expr),
            Expression::Binary { left, right, .. } => {
                self.nested(left);
                self.nested(right);
            }
            _ => {}
        }
    }
}

/// The binding a place starts from, and how many projections lead to the place (an index counts as reaching deep: an
/// element cannot be taken out of its collection).
fn path_root<'e>(e: &'e Expression<'_>) -> Option<(&'e str, usize)> {
    match e {
        Expression::Identifier { name, .. } => Some((name, 0)),
        Expression::FieldAccess { object, .. } => path_root(object).map(|(n, d)| (n, d + 1)),
        Expression::Index { object, index, .. } if !matches!(index, Expression::Range { .. }) => {
            path_root(object).map(|(n, d)| (n, d + 2))
        }
        _ => None,
    }
}

/// The binding of a field path (`m.at.name`), indexes excluded (`clone_facts::owned_element_reads` has those).
fn field_path_root<'e>(e: &'e Expression<'_>) -> Option<&'e str> {
    match e {
        Expression::Identifier { name, .. } => Some(name),
        Expression::FieldAccess { object, .. } => field_path_root(object),
        _ => None,
    }
}

/// The binding whose value a chain of calls starts from (`l.marks.iter().enumerate()`: `l`).
fn call_root<'e>(e: &'e Expression<'_>) -> Option<&'e str> {
    match e {
        Expression::MethodCall { object, .. } => call_root(object),
        Expression::TryOp { expr, .. } => call_root(expr),
        other => path_root(other).map(|(n, _)| n),
    }
}

fn peel(t: &Type) -> &Type {
    match t {
        Type::Reference(x) | Type::MutableReference(x) => peel(x),
        other => other,
    }
}

fn is_reference(t: &Type) -> bool {
    matches!(t, Type::Reference(_) | Type::MutableReference(_))
}

/// A reference anywhere in `t` that is part of the value (`Option<&T>`).
pub(super) fn mentions_reference(t: &Type) -> bool {
    match t {
        Type::Reference(_) | Type::MutableReference(_) => true,
        Type::Option(x) | Type::Vec(x) | Type::Array(x, _) => mentions_reference(x),
        Type::Result(a, b) => mentions_reference(a) || mentions_reference(b),
        Type::Parameterized(_, xs) | Type::Tuple(xs) => xs.iter().any(mentions_reference),
        _ => false,
    }
}

/// What one pass of a loop over a value of type `t` is handed, when that type says it.
fn item_type(t: &Type) -> Option<&Type> {
    match peel(t) {
        Type::Vec(x) | Type::Array(x, _) => Some(x),
        Type::Parameterized(n, xs)
            if xs.len() == 1 && crate::typing::core_surface::is_element_container(n) =>
        {
            Some(&xs[0])
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The escaping parts of `name` in `src`, in source order: `m:2 b` is the second `m` read in the body, a part of `b`. `lent`: its lent
    /// parameters. `calls`: the declared type of a call, by its method's name.
    fn escapes(src: &str, name: &str, lent: &[&str], calls: &[(&str, Type)]) -> Vec<String> {
        let tokens = crate::lexer::Lexer::new(src).tokenize_with_locations();
        let parser = Box::leak(Box::new(crate::parser::Parser::new(tokens)));
        let program = Box::leak(Box::new(parser.parse().expect("parse")));
        let decl = program
            .items
            .iter()
            .find_map(|i| match i {
                crate::parser::Item::Function { decl, .. } if decl.name == name => Some(decl),
                _ => None,
            })
            .expect("fn");
        let params: Vec<&str> = decl.parameters.iter().map(|p| p.name.as_str()).collect();
        let read_after = crate::ir::liveness::read_after(&params, &decl.body, false);
        let mut at: BTreeMap<usize, (usize, String, usize)> = BTreeMap::new();
        let mut call_types = BTreeMap::new();
        visit(&decl.body, &mut |e| {
            if let Expression::MethodCall { method, .. } = e {
                call_types.extend(
                    calls
                        .iter()
                        .filter(|(m, _)| m == method)
                        .map(|(_, t)| (node_id(e), t.clone())),
                );
            }
            if let Some(text) = field_text(e) {
                let same = at.values().filter(|(_, t, _)| *t == text).count();
                at.insert(node_id(e), (at.len(), text, same + 1));
            }
        });
        let lent = lent.iter().map(|s| s.to_string()).collect();
        let facts = Facts {
            lent: &lent,
            read_after: &read_after,
            call_types: &call_types,
            returns_owned: true,
        };
        let mut out: Vec<(usize, String)> = escaping_parts(&decl.body, &facts)
            .into_iter()
            .map(|(n, p)| {
                let (order, text, nth) = &at[&n];
                (*order, format!("{text}:{nth} {}", p.root))
            })
            .collect();
        out.sort();
        out.into_iter().map(|(_, part)| part).collect()
    }

    fn field_text(e: &Expression<'_>) -> Option<String> {
        match e {
            Expression::Identifier { name, .. } => Some(name.clone()),
            Expression::FieldAccess { object, field, .. } => {
                field_text(object).map(|o| format!("{o}.{field}"))
            }
            _ => None,
        }
    }

    fn visit<'a>(body: &[&'a Statement<'a>], f: &mut dyn FnMut(&'a Expression<'a>)) {
        for s in body {
            match s {
                Statement::Let { value, .. } | Statement::Assignment { value, .. } => {
                    visit_expr(value, f)
                }
                Statement::Return { value: Some(e), .. }
                | Statement::Break { value: Some(e), .. }
                | Statement::Expression { expr: e, .. } => visit_expr(e, f),
                Statement::If {
                    then_block,
                    else_block,
                    ..
                } => {
                    visit(then_block, f);
                    else_block.iter().for_each(|b| visit(b, f));
                }
                Statement::For { iterable, body, .. } => {
                    visit_expr(iterable, f);
                    visit(body, f);
                }
                Statement::Match { value, arms, .. } => {
                    visit_expr(value, f);
                    arms.iter().for_each(|a| visit_expr(a.body, f));
                }
                _ => {}
            }
        }
    }

    fn visit_expr<'a>(e: &'a Expression<'a>, f: &mut dyn FnMut(&'a Expression<'a>)) {
        f(e);
        match e {
            Expression::Block { statements, .. } => visit(statements, f),
            Expression::StructLiteral { fields, .. } => {
                fields.iter().for_each(|(_, x)| visit_expr(x, f))
            }
            Expression::Tuple { elements, .. } | Expression::Array { elements, .. } => {
                elements.iter().for_each(|x| visit_expr(x, f))
            }
            Expression::Call { arguments, .. } => {
                arguments.iter().for_each(|(_, a)| visit_expr(a, f))
            }
            _ => {}
        }
    }

    const TYPES: &str = "struct M { id: string }\nstruct B { ms: Vec<M>, one: Option<M> }\n";

    #[test]
    fn an_element_of_a_lent_value_escapes_where_it_is_consumed() {
        let src = format!("{TYPES}fn f(b: B) -> M {{\n for m in b.ms {{\n  take(m)\n  if ok(m.id) {{\n   return m\n  }}\n }}\n panic(\"\")\n}}\n");
        assert_eq!(
            escapes(&src, "f", &["b"], &[]),
            ["m:2 b"],
            "the return; not the argument, whose formal decides"
        );
        assert!(
            escapes(&src, "f", &[], &[]).is_empty(),
            "an owned value read no more gives its elements away"
        );
    }

    #[test]
    fn an_owned_value_read_again_keeps_its_elements() {
        let src = format!("{TYPES}fn f() -> B {{\n let ms = make()\n let mut last = make_one()\n for m in ms {{\n  last = m\n }}\n B {{ ms: ms, one: Some(last) }}\n}}\n");
        assert_eq!(escapes(&src, "f", &[], &[]), ["m:1 ms"]);
        let inside = format!("{TYPES}fn f(b: B) -> int {{\n let mut last = make_one()\n for m in b.ms {{\n  last = m\n  show(b)\n }}\n 0\n}}\n");
        assert_eq!(
            escapes(&inside, "f", &[], &[]),
            ["m:1 b"],
            "the loop body reads `b` too"
        );
    }

    #[test]
    fn an_alias_a_field_and_a_payload_are_parts_and_a_copy_or_a_shadow_is_not() {
        let src = format!("{TYPES}fn f(b: B) -> M {{\n for m in b.ms {{\n  let k = m\n  let mut own = m\n  if ok(own) {{\n   return own\n  }}\n  let s = [k, k]\n  let m = make_one()\n  return m\n }}\n match b.one {{\n  Some(o) => o,\n  None => panic(\"\"),\n }}\n}}\n");
        assert_eq!(
            escapes(&src, "f", &["b"], &[]),
            ["m:2 b", "k:1 b", "k:2 b", "o:1 b"]
        );
        let field = format!(
            "{TYPES}fn f(b: B) -> string {{\n for m in b.ms {{\n  return m.id\n }}\n \"\"\n}}\n"
        );
        assert_eq!(escapes(&field, "f", &["b"], &[]), ["m.id:1 b"]);
    }

    #[test]
    fn a_call_hands_out_parts_only_where_its_type_holds_references() {
        let one = || Type::Custom("M".into());
        let items = |t: Type| Type::Parameterized("Iterator".into(), vec![t]);
        let src = format!("{TYPES}fn f(b: B) -> M {{\n for (i, m) in b.ms.pairs() {{\n  if ok(i) {{\n   let t = [i]\n   return m\n  }}\n }}\n panic(\"\")\n}}\n");
        let lent = items(Type::Tuple(vec![
            Type::Custom("usize".into()),
            Type::Reference(Box::new(one())),
        ]));
        assert_eq!(
            escapes(&src, "f", &["b"], &[("pairs", lent)]),
            ["m:1 b"],
            "`m`, not the counter"
        );
        let owned = items(Type::Tuple(vec![Type::Custom("usize".into()), one()]));
        assert!(escapes(&src, "f", &["b"], &[("pairs", owned)]).is_empty());
        let held = format!("{TYPES}fn f(b: B) -> M {{\n let hit = b.ms.pick()\n match hit {{\n  Some(m) => m,\n  None => panic(\"\"),\n }}\n}}\n");
        let option = Type::Option(Box::new(Type::Reference(Box::new(one()))));
        assert_eq!(
            escapes(&held, "f", &["b"], &[("pick", option.clone())]),
            ["m:1 b"]
        );
        let owned = Type::Option(Box::new(one()));
        assert!(
            escapes(&held, "f", &["b"], &[("pick", owned)]).is_empty(),
            "an option of an element of its own holds no part"
        );
        let whole =
            format!("{TYPES}fn f(b: B) -> Option<M> {{\n let hit = b.ms.pick()\n return hit\n}}\n");
        assert!(
            escapes(&whole, "f", &["b"], &[("pick", option)]).is_empty(),
            "`hit` owns the option; the parts are inside it"
        );
    }
}
