//! Which moves some later read makes wrong: one forward walk over a function body in evaluation order.
//!
//! The state is the set of places that may have been moved on some path to here. A move adds its place, a new value
//! removes it, a read of a place in the set is the answer. Arms join, a `return` / `break` / `continue` / `panic`
//! ends its path, and a loop body is walked a second time when its first turn left something moved.

use super::facts::{Facts, Function};
use super::{MovedThenRead, Taken, Whole};
use crate::intrinsics::Intrinsic;
use crate::parser::ast::core::{EnumPatternBinding, Expression, MatchArm, Pattern, Statement};
use crate::parser::{Type, UnaryOp};
use std::collections::{BTreeMap, HashMap};

/// A binding of the function: two `let v` are two bindings.
type Binding = usize;

/// A binding, or a field path of one.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Place {
    binding: Binding,
    path: Vec<String>,
}

impl Place {
    /// One of the two is (a part of) the other.
    fn overlaps(&self, other: &Place) -> bool {
        self.binding == other.binding && self.path.iter().zip(&other.path).all(|(a, b)| a == b)
    }

    fn holds(&self, part: &Place) -> bool {
        self.overlaps(part) && self.path.len() <= part.path.len()
    }
}

/// Places that may be moved here, with the move that did it (an index into `Walk::moves`); `None`: no path leads here.
type State = Option<BTreeMap<Place, usize>>;

fn join(a: State, b: State) -> State {
    match (a, b) {
        (Some(mut a), Some(b)) => {
            for (place, by) in b {
                a.entry(place).or_insert(by);
            }
            Some(a)
        }
        (a, b) => a.or(b),
    }
}

struct Loop<'a, 'ast> {
    label: Option<&'a str>,
    stmt: &'a Statement<'ast>,
    /// The paths that leave the loop, and those that start its next turn.
    broke: State,
    continued: State,
    /// The second walk of the body: what it finds, the next turn reads.
    again: bool,
}

/// What a binding holds.
pub(super) struct Local {
    /// The value itself (a parameter the solver made owned, a `let` of a new value), not a view of one.
    owned: bool,
    /// The type its initializer has, for a read the declarations do not type.
    pub type_: Option<Type>,
}

pub(super) struct Walk<'a, 'ast> {
    pub facts: &'a Facts<'a, 'ast>,
    pub f: Function<'a, 'ast>,
    scopes: Vec<HashMap<&'a str, Binding>>,
    locals: Vec<Local>,
    state: State,
    loops: Vec<Loop<'a, 'ast>>,
    /// Every move by its expression, with its answer once a read is found.
    moves: Vec<(MovedThenRead<'a, 'ast>, bool)>,
    /// Inside a closure or a task: its reads count where it is written. What it consumes of the bindings before this one
    /// is its own copy or capture; the later ones are its locals.
    own_from: Binding,
}

/// The wrong moves of one function.
pub(super) fn function<'a, 'ast>(
    facts: &'a Facts<'a, 'ast>,
    f: Function<'a, 'ast>,
) -> Vec<MovedThenRead<'a, 'ast>> {
    let mut w = Walk {
        facts,
        f,
        scopes: vec![HashMap::new()],
        locals: Vec::new(),
        state: Some(BTreeMap::new()),
        loops: Vec::new(),
        moves: Vec::new(),
        own_from: 0,
    };
    for p in &f.analyzed.decl.parameters {
        let owned = !is_reference(&p.type_) && facts.owns_parameter(f, &p.name);
        w.bind(&p.name, owned, None);
    }
    w.statements(&f.analyzed.decl.body);
    w.moves
        .into_iter()
        .filter(|(_, read)| *read)
        .map(|(m, _)| m)
        .collect()
}

fn is_reference(t: &Type) -> bool {
    matches!(t, Type::Reference(_) | Type::MutableReference(_))
}

impl<'a, 'ast> Walk<'a, 'ast> {
    fn bind(&mut self, name: &'a str, owned: bool, type_: Option<Type>) {
        let id = self.locals.len();
        self.locals.push(Local { owned, type_ });
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name, id);
        }
    }

    fn lookup(&self, name: &str) -> Option<Binding> {
        self.scopes.iter().rev().find_map(|s| s.get(name)).copied()
    }

    pub(super) fn local(&self, name: &str) -> Option<&Local> {
        self.lookup(name).map(|binding| &self.locals[binding])
    }

    fn bind_pattern(&mut self, p: &'a Pattern<'ast>, owned: bool) {
        match p {
            Pattern::Identifier(n) | Pattern::MutBinding(n) => self.bind(n, owned, None),
            Pattern::Ref(n) | Pattern::RefMut(n) => self.bind(n, false, None),
            Pattern::Tuple(ps) | Pattern::Or(ps) => {
                ps.iter().for_each(|p| self.bind_pattern(p, owned))
            }
            Pattern::Reference(p) => self.bind_pattern(p, false),
            Pattern::EnumVariant(_, b) => match b {
                EnumPatternBinding::Single(n) => self.bind(n, owned, None),
                EnumPatternBinding::Tuple(ps) => {
                    ps.iter().for_each(|p| self.bind_pattern(p, owned))
                }
                EnumPatternBinding::Struct(fs, _) => {
                    fs.iter().for_each(|(_, p)| self.bind_pattern(p, owned))
                }
                EnumPatternBinding::None | EnumPatternBinding::Wildcard => {}
            },
            Pattern::Wildcard | Pattern::Literal(_) | Pattern::Range { .. } => {}
        }
    }

    fn scoped(&mut self, inside: impl FnOnce(&mut Self)) {
        self.scopes.push(HashMap::new());
        inside(self);
        self.scopes.pop();
    }

    /// `v` or `v.f.g`, with `v` a binding of the function.
    fn place(&self, e: &Expression<'ast>) -> Option<Place> {
        match e {
            Expression::Identifier { name, .. } => self.lookup(name).map(|binding| Place {
                binding,
                path: Vec::new(),
            }),
            Expression::FieldAccess { object, field, .. } => {
                let mut place = self.place(object)?;
                place.path.push(field.clone());
                Some(place)
            }
            _ => None,
        }
    }

    /// A read of `place`: each move that may have emptied it is wrong.
    fn read(&mut self, place: &Place) {
        let Some(state) = &self.state else { return };
        let by: Vec<usize> = state
            .iter()
            .filter(|(moved, _)| moved.overlaps(place))
            .map(|(_, by)| *by)
            .collect();
        let again_in = self.loops.iter().rev().find(|l| l.again).map(|l| l.stmt);
        for by in by {
            let (m, read) = &mut self.moves[by];
            if !*read {
                *read = true;
                m.again_in = again_in;
            }
        }
    }

    /// `place` gets a new value.
    fn renew(&mut self, place: &Place) {
        if let Some(state) = &mut self.state {
            state.retain(|moved, _| !place.holds(moved));
        }
    }

    /// The use takes the value of `e`, or the value each branch or block of it ends in. The answer: that value is one of
    /// its own, not a view into another (an element, or a field of something borrowed, may be bound by reference).
    fn take(
        &mut self,
        e: &'a Expression<'ast>,
        how: Taken,
        call: Option<&'a Expression<'ast>>,
    ) -> bool {
        if let Expression::Block { statements, .. } = e {
            let mut own = false;
            self.scoped(|w| own = w.block(statements, Some((how, call))));
            return own;
        }
        let Some(place) = self.place(e) else {
            self.expression(e);
            return !matches!(
                e,
                Expression::Index { .. }
                    | Expression::Unary {
                        op: UnaryOp::Ref | UnaryOp::MutRef | UnaryOp::Deref,
                        ..
                    }
            );
        };
        let own = self.locals[place.binding].owned;
        self.read(&place);
        if own && place.binding >= self.own_from {
            self.move_out(e, place, how, call);
        }
        own
    }

    /// `place`, written as `e`, passes to the use; a value that is copied there stays.
    fn move_out(
        &mut self,
        e: &'a Expression<'ast>,
        place: Place,
        how: Taken,
        call: Option<&'a Expression<'ast>>,
    ) {
        let Some(ty) = self.type_of(e) else { return };
        // The loop list copies a field (`field_copy_sites`), and what no place can copy is moved into any list.
        let how = match how {
            Taken::LoopList
                if !place.path.is_empty() || self.facts.cannot_be_copied(self.f, &ty) =>
            {
                Taken::Element { of: Whole::List }
            }
            how => how,
        };
        if !(self.facts.cannot_be_copied(self.f, &ty)
            || how == Taken::LoopList && self.facts.is_moved_whole(self.f, &ty))
        {
            return;
        }
        let known = self.moves.iter().position(|(m, _)| std::ptr::eq(m.at, e));
        let by = known.unwrap_or_else(|| {
            let mut root = e;
            while let Expression::FieldAccess { object, .. } = root {
                root = object;
            }
            let var = match root {
                Expression::Identifier { name, .. } => name.clone(),
                _ => String::new(),
            };
            self.moves.push((
                MovedThenRead {
                    var,
                    path: place.path.clone(),
                    how,
                    at: e,
                    call,
                    again_in: None,
                },
                false,
            ));
            self.moves.len() - 1
        });
        if let Some(state) = &mut self.state {
            state.insert(place, by);
        }
    }

    fn elements(&mut self, elements: &[&'a Expression<'ast>], of: &Whole) {
        for e in elements {
            self.take(e, Taken::Element { of: of.clone() }, None);
        }
    }

    fn all(&mut self, es: &[&'a Expression<'ast>]) {
        es.iter().for_each(|e| self.expression(e));
    }

    fn captured(&mut self, inside: impl FnOnce(&mut Self)) {
        let own_from = std::mem::replace(&mut self.own_from, self.locals.len());
        let state = self.state.clone();
        self.scoped(inside);
        self.state = state;
        self.own_from = own_from;
    }

    fn expression(&mut self, e: &'a Expression<'ast>) {
        if let Some(place) = self.place(e) {
            return self.read(&place);
        }
        match e {
            Expression::Identifier { .. } | Expression::Literal { .. } => {}
            Expression::Binary { left, right, .. } => self.all(&[left, right]),
            Expression::Range { start, end, .. } => self.all(&[start, end]),
            Expression::Index { object, index, .. } => self.all(&[object, index]),
            Expression::Unary { operand: e, .. }
            | Expression::FieldAccess { object: e, .. }
            | Expression::Cast { expr: e, .. }
            | Expression::TryOp { expr: e, .. }
            | Expression::Await { expr: e, .. }
            | Expression::Scope { body: e, .. } => self.expression(e),
            Expression::Tuple { elements, .. } => self.elements(elements, &Whole::Tuple),
            Expression::Array { elements, .. } => self.elements(elements, &Whole::List),
            Expression::StructLiteral { name, fields, .. } => {
                let values: Vec<_> = fields.iter().map(|(_, v)| *v).collect();
                self.elements(&values, &Whole::Named(name.clone()));
            }
            Expression::MapLiteral { pairs, .. } => pairs
                .iter()
                .for_each(|(k, v)| self.elements(&[k, v], &Whole::Map)),
            Expression::Call {
                function,
                arguments,
                ..
            } => self.call(e, function, arguments),
            Expression::MethodCall {
                object,
                method,
                arguments,
                ..
            } => self.method_call(e, object, method, arguments),
            Expression::MacroInvocation { name, args, .. } => self.macro_call(name, args),
            Expression::Closure {
                parameters, body, ..
            } => self.captured(|w| {
                parameters
                    .iter()
                    .flat_map(|p| parameter_names(p))
                    .for_each(|n| w.bind(n, false, None));
                w.expression(body);
            }),
            Expression::AsyncCall { expr, .. } | Expression::SpawnCall { expr, .. } => {
                self.captured(|w| w.expression(expr))
            }
            Expression::Select { arms, .. } => {
                arms.iter()
                    .filter_map(|a| a.source)
                    .for_each(|s| self.expression(s));
                self.branches(arms.iter(), |w, a| {
                    w.bind_pattern(&a.pattern, false);
                    w.expression(a.body);
                });
            }
            Expression::Block { statements, .. } => self.scoped(|w| w.statements(statements)),
        }
    }

    fn macro_call(&mut self, name: &str, args: &[&'a Expression<'ast>]) {
        match Intrinsic::from_macro_name(name) {
            Some(Intrinsic::Vec) => self.elements(args, &Whole::List),
            known => {
                self.all(args);
                if known.is_some_and(Intrinsic::diverges) {
                    self.state = None;
                }
            }
        }
    }

    fn call(
        &mut self,
        call: &'a Expression<'ast>,
        function: &'a Expression<'ast>,
        arguments: &'a [(Option<String>, &'a Expression<'ast>)],
    ) {
        let Some(path) = self.function_path(function) else {
            self.expression(function);
            return arguments.iter().for_each(|(_, a)| self.expression(a));
        };
        if let Some(callee) = self.facts.callee(self.f, &path) {
            return self.arguments(call, callee, arguments);
        }
        if crate::type_classification::is_language_level_payload_call_name(&path) {
            let values: Vec<_> = arguments.iter().map(|(_, a)| *a).collect();
            return self.elements(&values, &Whole::Named(path));
        }
        arguments.iter().for_each(|(_, a)| self.expression(a));
        if Intrinsic::from_call_name(&path).is_some_and(Intrinsic::diverges)
            || self.facts.never_returns(self.f, &path)
        {
            self.state = None;
        }
    }

    /// The path of a function or a module, not of a value a binding holds.
    pub(super) fn function_path(&self, e: &Expression<'ast>) -> Option<String> {
        path_of(e).filter(|p| self.lookup(p.split("::").next().unwrap_or(p)).is_none())
    }

    /// Arguments of a function of the file: an owned parameter takes its argument.
    fn arguments(
        &mut self,
        call: &'a Expression<'ast>,
        callee: Function<'a, 'ast>,
        arguments: &'a [(Option<String>, &'a Expression<'ast>)],
    ) {
        let formals = &callee.analyzed.decl.parameters;
        let by_position = formals.iter().skip(usize::from(
            self.has_receiver(callee) && matches!(call, Expression::MethodCall { .. }),
        ));
        for ((label, a), positional) in arguments
            .iter()
            .zip(by_position.map(Some).chain(std::iter::repeat(None)))
        {
            let named = label
                .as_ref()
                .and_then(|l| formals.iter().find(|p| p.name == *l));
            match named.or(positional) {
                Some(p)
                    if !is_reference(&p.type_) && self.facts.owns_parameter(callee, &p.name) =>
                {
                    self.take(
                        a,
                        Taken::Argument {
                            callee: callee.ir.name.clone(),
                        },
                        Some(call),
                    );
                }
                _ => self.expression(a),
            }
        }
    }

    fn has_receiver(&self, callee: Function<'a, 'ast>) -> bool {
        callee
            .analyzed
            .decl
            .parameters
            .first()
            .is_some_and(|p| p.name == "self")
    }

    fn method_call(
        &mut self,
        call: &'a Expression<'ast>,
        object: &'a Expression<'ast>,
        method: &'a str,
        arguments: &'a [(Option<String>, &'a Expression<'ast>)],
    ) {
        // `geo.area(v)`, `Shape.new(v)`: a function by its path, the receiver names no value
        let module = self.function_path(object);
        if let Some(callee) =
            module.and_then(|p| self.facts.callee(self.f, &format!("{p}::{method}")))
        {
            return self.arguments(call, callee, arguments);
        }
        let ends = path_of(object)
            .is_some_and(|p| self.facts.never_returns(self.f, &format!("{p}::{method}")));
        let receiver = self.type_of(object);
        match receiver
            .as_ref()
            .and_then(|t| self.facts.method(self.f, t, method))
        {
            Some(callee) => {
                self.expression(object);
                self.arguments(call, callee, arguments);
                if self.facts.owns_parameter(callee, "self") {
                    self.take_receiver(object, &callee.ir.name, call);
                }
            }
            None => {
                let empties = receiver
                    .as_ref()
                    .is_some_and(|t| self.facts.std_method_empties(self.f, t, method));
                self.expression(object);
                for (i, (_, a)) in arguments.iter().enumerate() {
                    if receiver
                        .as_ref()
                        .is_some_and(|t| self.facts.std_method_takes(t, method, i))
                    {
                        self.take(
                            a,
                            Taken::Argument {
                                callee: method.to_string(),
                            },
                            Some(call),
                        );
                    } else {
                        self.expression(a);
                    }
                }
                if empties {
                    self.take_receiver(object, method, call);
                }
                if ends {
                    self.state = None;
                }
            }
        }
    }

    /// The receiver is evaluated first and moved when the call starts: `v.m(v.len())` reads it before. Only a place can
    /// be left empty, and it was walked already (a chain of calls is walked once, not once per call).
    fn take_receiver(
        &mut self,
        object: &'a Expression<'ast>,
        method: &str,
        call: &'a Expression<'ast>,
    ) {
        if self.place(object).is_some() {
            let method = method.to_string();
            self.take(object, Taken::Receiver { method }, Some(call));
        }
    }

    /// Runs `each` arm from the same state; afterwards any of them may have run.
    fn branches<T>(&mut self, arms: impl Iterator<Item = T>, mut each: impl FnMut(&mut Self, T)) {
        let before = self.state.clone();
        let mut after: State = None;
        for arm in arms {
            self.state = before.clone();
            self.scoped(|w| each(w, arm));
            after = join(after, self.state.take());
        }
        self.state = after;
    }

    fn statements(&mut self, body: &'a [&'ast Statement<'ast>]) {
        self.block(body, None);
    }

    /// `tail`: the value of the last statement is taken by the use the block stands in; the answer is [`Self::take`]'s.
    fn block(
        &mut self,
        body: &'a [&'ast Statement<'ast>],
        tail: Option<(Taken, Option<&'a Expression<'ast>>)>,
    ) -> bool {
        let Some((last, before)) = body.split_last() else {
            return false;
        };
        before.iter().for_each(|s| self.statement(s));
        let Some((how, call)) = tail else {
            self.statement(last);
            return false;
        };
        let mut own = true;
        match last {
            Statement::Expression { expr, .. } => own = self.take(expr, how, call),
            Statement::If {
                condition,
                then_block,
                else_block,
                ..
            } => {
                self.expression(condition);
                let arms: [&'a [&'ast Statement<'ast>]; 2] =
                    [then_block, else_block.as_deref().unwrap_or(&[])];
                self.branches(arms.into_iter(), |w, arm| {
                    own &= w.block(arm, Some((how.clone(), call)))
                });
            }
            Statement::Match { value, arms, .. } => {
                self.expression(value);
                self.branches(arms.iter(), |w, arm: &'a MatchArm<'ast>| {
                    w.enter_arm(arm);
                    own &= w.take(arm.body, how.clone(), call);
                });
            }
            // a path that leaves the function or the loop gives no value of another kind
            _ => {
                self.statement(last);
                own = self.state.is_none() || matches!(last, Statement::Loop { .. });
            }
        }
        own
    }

    fn enter_arm(&mut self, arm: &'a MatchArm<'ast>) {
        self.bind_pattern(&arm.pattern, false);
        arm.guard.iter().for_each(|g| self.expression(g));
    }

    fn statement(&mut self, s: &'a Statement<'ast>) {
        match s {
            Statement::Expression { expr, .. } => self.expression(expr),
            Statement::Let {
                pattern,
                value,
                else_block,
                type_,
                ..
            } => self.let_statement(pattern, type_.as_ref(), value, else_block.as_deref()),
            Statement::Const { value, .. } | Statement::Static { value, .. } => {
                self.expression(value)
            }
            Statement::Assignment {
                target,
                value,
                compound_op,
                ..
            } => {
                let place = self.place(target);
                match &place {
                    Some(_) if compound_op.is_none() => drop(self.take(
                        value,
                        Taken::Assigned {
                            to: written(target),
                        },
                        None,
                    )),
                    _ => self.expression(value),
                }
                match place {
                    Some(place) if compound_op.is_none() => {
                        // `v.f = x` fills a part of a value that is there
                        if let Some(owner) = place.path.split_last().map(|(_, up)| Place {
                            binding: place.binding,
                            path: up.to_vec(),
                        }) {
                            let gone = self
                                .state
                                .as_ref()
                                .is_some_and(|st| st.keys().any(|moved| moved.holds(&owner)));
                            if gone {
                                self.read(&owner);
                            }
                        }
                        self.renew(&place);
                    }
                    _ => self.expression(target),
                }
            }
            Statement::Return { value, .. } => {
                value.iter().for_each(|v| self.expression(v));
                self.state = None;
            }
            Statement::If {
                condition,
                then_block,
                else_block,
                ..
            } => {
                self.expression(condition);
                let arms: [&'a [&'ast Statement<'ast>]; 2] =
                    [then_block, else_block.as_deref().unwrap_or(&[])];
                self.branches(arms.into_iter(), |w, arm| w.statements(arm));
            }
            Statement::Match { value, arms, .. } => {
                self.expression(value);
                self.branches(arms.iter(), |w, arm: &'a MatchArm<'ast>| {
                    w.enter_arm(arm);
                    w.expression(arm.body);
                });
            }
            Statement::For {
                pattern,
                iterable,
                body,
                label,
                ..
            } => {
                match iterable {
                    Expression::Array { elements, .. } => elements
                        .iter()
                        .for_each(|e| drop(self.take(e, Taken::LoopList, None))),
                    _ => self.expression(iterable),
                }
                let before = self.state.clone();
                self.turns(s, label.as_deref(), |w| {
                    w.bind_pattern(pattern, false);
                    w.statements(body);
                });
                self.state = join(before, self.state.take());
            }
            Statement::While {
                condition,
                body,
                label,
                ..
            } => {
                let mut left: State = None;
                self.turns(s, label.as_deref(), |w| {
                    w.expression(condition);
                    left = join(left.take(), w.state.clone());
                    w.statements(body);
                });
                self.state = join(left, self.state.take());
            }
            Statement::Loop { body, label, .. } => {
                self.turns(s, label.as_deref(), |w| w.statements(body));
                // a `loop` ends only where it breaks
            }
            Statement::Defer { statement, .. } => self.captured(|w| w.statement(statement)),
            Statement::Break { label, value, .. } => {
                value.iter().for_each(|v| self.expression(v));
                let state = self.state.take();
                if let Some(l) = self.target_loop(label.as_deref()) {
                    l.broke = join(l.broke.take(), state);
                }
            }
            Statement::Continue { label, .. } => {
                let state = self.state.take();
                if let Some(l) = self.target_loop(label.as_deref()) {
                    l.continued = join(l.continued.take(), state);
                }
            }
            Statement::Use { .. } => {}
        }
    }

    fn target_loop(&mut self, label: Option<&str>) -> Option<&mut Loop<'a, 'ast>> {
        self.loops
            .iter_mut()
            .rev()
            .find(|l| label.is_none() || l.label == label)
    }

    /// One turn of a loop, and a second one when the first left a place moved that was not. The state afterwards is
    /// that of every way out: `break`, and for a loop with a condition the end of a turn (`Loop` drops the latter).
    fn turns(
        &mut self,
        stmt: &'a Statement<'ast>,
        label: Option<&'a str>,
        mut body: impl FnMut(&mut Self),
    ) {
        let before = self.state.clone();
        let endless = matches!(stmt, Statement::Loop { .. });
        self.loops.push(Loop {
            label,
            stmt,
            broke: None,
            continued: None,
            again: false,
        });
        self.scoped(&mut body);
        let mut ended = self.end_of_turn();
        if ended.is_some() && ended != before {
            if let Some(l) = self.loops.last_mut() {
                l.again = true;
            }
            self.state = ended.clone();
            self.scoped(&mut body);
            ended = join(ended, self.end_of_turn());
        }
        let broke = self.loops.pop().and_then(|l| l.broke);
        self.state = if endless { broke } else { join(ended, broke) };
    }

    fn end_of_turn(&mut self) -> State {
        let fell_through = self.state.take();
        let continued = self.loops.last_mut().and_then(|l| l.continued.take());
        join(fell_through, continued)
    }

    fn let_statement(
        &mut self,
        pattern: &'a Pattern<'ast>,
        declared: Option<&Type>,
        value: &'a Expression<'ast>,
        else_block: Option<&'a [&'ast Statement<'ast>]>,
    ) {
        let type_ = self.type_of(value);
        let own = match pattern {
            Pattern::Identifier(to) | Pattern::MutBinding(to) => {
                self.take(value, Taken::Let { to: to.clone() }, None)
            }
            _ => {
                self.expression(value);
                self.place(value)
                    .map_or(!matches!(value, Expression::Index { .. }), |p| {
                        self.locals[p.binding].owned
                    })
            }
        };
        if let Some(block) = else_block {
            let before = self.state.clone();
            self.scoped(|w| w.statements(block));
            self.state = join(before, self.state.take());
        }
        let owned = own && !declared.is_some_and(is_reference);
        match pattern {
            Pattern::Identifier(n) | Pattern::MutBinding(n) => {
                let type_ = if owned {
                    declared.cloned().or(type_)
                } else {
                    None
                };
                self.bind(n, owned, type_);
            }
            _ => self.bind_pattern(pattern, owned),
        }
    }
}

/// `f`, `geo::f`, `geo.f`: the path a callee or a module is written with.
fn path_of(e: &Expression<'_>) -> Option<String> {
    match e {
        Expression::Identifier { name, .. } => Some(name.clone()),
        Expression::FieldAccess { object, field, .. } => {
            path_of(object).map(|p| format!("{p}::{field}"))
        }
        _ => None,
    }
}

/// `v.f` as the source writes it.
fn written(place: &Expression<'_>) -> String {
    match place {
        Expression::Identifier { name, .. } => name.clone(),
        Expression::FieldAccess { object, field, .. } => format!("{}.{field}", written(object)),
        _ => String::new(),
    }
}

/// The names a closure parameter binds, as written: `x`, `x: int`, `(k, v)`, `mut acc`.
fn parameter_names(p: &str) -> impl Iterator<Item = &str> {
    let pattern = p.split(':').next().unwrap_or(p);
    pattern
        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|n| !n.is_empty() && *n != "mut")
}
