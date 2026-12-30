//! Values with more than one way to come about, as machine code: a pure helper whose body returns early, and an `if`
//! used as a value (docs/design/interp-soundness/inline-step.md, "Early returns").
//!
//! Every way a value is made ends in a jump to one block, the join, whose parameters are the value's bits: one for a
//! scalar, one per field for a struct. What lies between is `let`s, `if`s and `return`s, so nothing the program sees has
//! changed when a check inside fails: the unit leaves at the caller's statement, as for a helper that is one expression.

use super::kinds::Ty;
use super::lower::{Bind, Lo, Val, E, NO_SLOT};
use super::lower_struct::{Out, VVal};
use crate::interpreter::engine::FuncDef;
use crate::interpreter::int::IntTy;
use crate::interpreter::value::FloatTy;
use crate::parser::{Pattern, Statement};
use cranelift_codegen::ir::{types, Block, InstBuilder};
use std::rc::Rc;

type S = &'static Statement<'static>;

/// Where a value is wanted: the join, and what the first way to it made.
struct Join {
    block: Block,
    shape: Option<Shape>,
}

/// What a value is made of (its bits are the join's parameters, in this order).
#[derive(Clone)]
enum Shape {
    Scalar(Ty),
    Struct {
        name: Rc<str>,
        copy: bool,
        fields: Vec<(Rc<str>, Ty)>,
    },
}

/// Does a statement list have another way out than its last expression?
pub(super) fn branches(body: &[S]) -> bool {
    body.iter()
        .any(|s| matches!(s, Statement::If { .. } | Statement::Return { .. }))
}

/// Is `body` made of what `ways` lowers (`tail`: its last statement gives the value)? Asked before anything is emitted.
fn ways_ok(body: &[S], tail: bool, returns: bool) -> bool {
    let n = body.len();
    body.iter().enumerate().all(|(i, s)| match s {
        Statement::Let {
            pattern: Pattern::Identifier(_) | Pattern::MutBinding(_),
            type_: None,
            else_block: None,
            ..
        } => returns,
        Statement::If {
            then_block,
            else_block,
            ..
        } => {
            let tail = tail && i + 1 == n && else_block.is_some();
            ways_ok(then_block, tail, returns)
                && else_block
                    .as_ref()
                    .is_none_or(|b| ways_ok(b, tail, returns))
        }
        Statement::Return { value: Some(_), .. } => returns,
        Statement::Expression { .. } => tail && i + 1 == n,
        _ => false,
    })
}

/// The type of a value that one way makes an `a` and another a `b`: an untyped literal among `f64`s or `i64`s is one of
/// them, with the same bits.
fn meet(a: Ty, b: Ty) -> Option<Ty> {
    match (a, b) {
        (a, b) if a == b => Some(a),
        (Ty::Flt(FloatTy::Lit), t @ Ty::Flt(FloatTy::F64))
        | (t @ Ty::Flt(FloatTy::F64), Ty::Flt(FloatTy::Lit)) => Some(t),
        (Ty::Int(IntTy::Lit), t @ Ty::Int(IntTy::I64))
        | (t @ Ty::Int(IntTy::I64), Ty::Int(IntTy::Lit)) => Some(t),
        _ => None,
    }
}

impl Lo<'_, '_> {
    /// The value of a pure helper with early returns. `None` after a branch was emitted refuses the unit, which is then
    /// lowered again with this helper left to the closures (`Lo::left_out`).
    pub(super) fn body_with_returns(&mut self, f: &Rc<FuncDef>) -> Option<Out> {
        let id = Rc::as_ptr(f) as usize;
        if self.left_out.contains(&id)
            || self.it.fast_off("purereturn")
            || !ways_ok(f.body, true, true)
        {
            return None;
        }
        let r = self.value_of(f.body, Some(f));
        if r.is_none() {
            self.refused(|| format!("a way through `{}` machine code does not lower", f.name));
            self.left_out.insert(id);
        }
        self.pureret |= r.is_some();
        r
    }

    /// `if c { a } else { b }` as a value: each branch is an expression, or another such `if`.
    pub(super) fn if_value(&mut self, s: S) -> Option<Val> {
        let id = s as *const Statement as usize;
        let list = std::slice::from_ref(&s);
        if self.left_out.contains(&id)
            || self.it.fast_off("purereturn")
            || !ways_ok(list, true, false)
        {
            return None;
        }
        // the list lives as long as the program: `s` is the block's own element
        let r = match s {
            Statement::If { .. } => self.if_ways(s),
            _ => None,
        };
        match r {
            Some(Out::Scalar(v)) => {
                self.pureret = true;
                Some(v)
            }
            _ => {
                self.left_out.insert(id);
                None
            }
        }
    }

    fn if_ways(&mut self, s: S) -> Option<Out> {
        let mut join = Join {
            block: self.b.create_block(),
            shape: None,
        };
        self.open_joins += 1;
        self.way_if(s, None, true, &mut join)?.then_some(())?;
        self.open_joins -= 1;
        self.joined(join)
    }

    fn value_of(&mut self, body: &'static [S], f: Option<&Rc<FuncDef>>) -> Option<Out> {
        let mut join = Join {
            block: self.b.create_block(),
            shape: None,
        };
        // until the join is reached a failure leaves blocks half-built: the statement cannot run in the closures
        self.open_joins += 1;
        self.ways(body, f, true, &mut join)?.then_some(())?;
        self.open_joins -= 1;
        self.joined(join)
    }

    /// The join's parameters as the value.
    fn joined(&mut self, join: Join) -> Option<Out> {
        self.b.switch_to_block(join.block);
        self.b.seal_block(join.block);
        let bits = self.b.block_params(join.block).to_vec();
        Some(match join.shape? {
            Shape::Scalar(t) => Out::Scalar(Val::of(self.from_bits(bits[0], t), t)),
            Shape::Struct { name, copy, fields } => {
                let fields = fields
                    .into_iter()
                    .zip(bits)
                    .map(|((n, t), x)| (n, Val::of(self.from_bits(x, t), t)))
                    .collect();
                Out::Struct(VVal { name, copy, fields })
            }
        })
    }

    /// Lower a statement list; `Some(true)`: every way through it ends at the join.
    fn ways(
        &mut self,
        body: &'static [S],
        f: Option<&Rc<FuncDef>>,
        tail: bool,
        join: &mut Join,
    ) -> Option<bool> {
        self.push_scope();
        let mut ended = false;
        for (i, s) in body.iter().enumerate() {
            let tail = tail && i + 1 == body.len();
            ended = match s {
                Statement::Let { .. } => {
                    if self.helper_let(s).is_none() {
                        self.refused(|| format!("a helper's {s:?}"));
                        return None;
                    }
                    false
                }
                Statement::If { .. } => self.way_if(s, f, tail, join)?,
                Statement::Return { value: Some(e), .. } => {
                    self.arrive(e, f, join)?;
                    true
                }
                Statement::Expression { expr, .. } if tail => {
                    self.arrive(expr, f, join)?;
                    true
                }
                _ => return None,
            };
            if ended {
                break; // what follows is never reached
            }
        }
        self.pop_scope();
        Some(ended)
    }

    fn way_if(
        &mut self,
        s: S,
        f: Option<&Rc<FuncDef>>,
        tail: bool,
        join: &mut Join,
    ) -> Option<bool> {
        let Statement::If {
            condition,
            then_block,
            else_block,
            ..
        } = s
        else {
            return None;
        };
        let tail = tail && else_block.is_some();
        let c = self.cond(condition)?;
        let (tb, eb, next) = (
            self.b.create_block(),
            self.b.create_block(),
            self.b.create_block(),
        );
        // test-only mutant `pureway` (debug builds): the ways of an `if` are taken the other way round
        if super::kinds::mutant(self.it, "pureway") {
            self.b.ins().brif(c, eb, &[], tb, &[]);
        } else {
            self.b.ins().brif(c, tb, &[], eb, &[]);
        }
        let mut ended = true;
        for (block, list) in [(tb, Some(then_block)), (eb, else_block.as_ref())] {
            self.b.switch_to_block(block);
            self.b.seal_block(block);
            let done = match list {
                Some(list) => self.ways(list, f, tail, join)?,
                None => false,
            };
            if !done {
                self.b.ins().jump(next, &[]);
            }
            ended &= done;
        }
        if !ended {
            self.b.switch_to_block(next);
            self.b.seal_block(next);
        }
        Some(ended)
    }

    /// `let x = e` inside a helper.
    pub(super) fn helper_let(&mut self, s: S) -> Option<()> {
        let Statement::Let {
            pattern: Pattern::Identifier(n) | Pattern::MutBinding(n),
            type_: None,
            value,
            else_block: None,
            ..
        } = s
        else {
            return None;
        };
        if self.struct_valued(value) {
            let v = self.vexpr(value)?;
            self.bind_struct(n.as_str(), v, NO_SLOT);
        } else {
            let v = self.expr(value)?;
            let id = self.new_var(NO_SLOT, v.ty, true);
            self.def(id, v.v);
            self.bind(n.as_str(), Bind::Var(id));
        }
        Some(())
    }

    /// Jump to the join with the value of `e` (a helper's result: coerced to its declared type).
    fn arrive(&mut self, e: E, f: Option<&Rc<FuncDef>>, join: &mut Join) -> Option<()> {
        let out = match f {
            Some(f) => self.result_of(e, f)?,
            None if self.struct_valued(e) => return None,
            None => Out::Scalar(self.expr(e)?),
        };
        let (shape, vals) = match out {
            Out::Scalar(v) => (Shape::Scalar(v.ty), vec![v]),
            Out::Struct(v) => {
                let (fields, vals) = v.fields.into_iter().map(|(n, x)| ((n, x.ty), x)).unzip();
                (
                    Shape::Struct {
                        name: v.name,
                        copy: v.copy,
                        fields,
                    },
                    vals,
                )
            }
        };
        let shape = match (join.shape.take(), shape) {
            (None, s) => {
                for _ in &vals {
                    self.b.append_block_param(join.block, types::I64);
                }
                s
            }
            (Some(Shape::Scalar(a)), Shape::Scalar(b)) => Shape::Scalar(meet(a, b)?),
            (
                Some(Shape::Struct { name, copy, fields }),
                Shape::Struct {
                    name: n2,
                    copy: c2,
                    fields: f2,
                },
            ) => {
                if name != n2 || copy != c2 || fields != f2 {
                    return None;
                }
                Shape::Struct { name, copy, fields }
            }
            _ => return None,
        };
        join.shape = Some(shape);
        let args: Vec<_> = vals
            .into_iter()
            .map(|x| self.to_bits(x.v, x.ty).into())
            .collect();
        self.b.ins().jump(join.block, &args);
        Some(())
    }

    /// `e` as the result of `f`: coerced to its declared return type.
    pub(super) fn result_of(&mut self, e: E, f: &Rc<FuncDef>) -> Option<Out> {
        let ret = f.ret?;
        if self.struct_valued(e) {
            let v = self.vexpr(e)?;
            let declared = match ret {
                crate::parser::Type::Custom(n) if n == "Self" => f.self_ty.as_deref()?.to_string(),
                crate::parser::Type::Custom(n) => n.clone(),
                _ => return None,
            };
            return (*v.name == *declared).then_some(Out::Struct(v));
        }
        let v = self.expr(e)?;
        Some(Out::Scalar(self.coerce(v, ret)?))
    }
}
