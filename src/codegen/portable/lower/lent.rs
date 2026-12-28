//! Methods declared `-> &mut T` on the Go/JS/TS backends: a call is a place, not a value.
//!
//! `pool.slot(i)` of `fn slot(self, i: int) -> &mut P { &mut self.items[i] }` must alias the element it names. Neither target has a
//! reference to give back, so the call is lowered to the place itself, `pool.items[i]`: the declaration says that the result is one,
//! the body says which. `let p = pool.slot(i)` then binds `p` to that place (`PK::BorrowMut`), and `pool.slot(i).x = 1` writes
//! through it. `std::arena`'s `get_mut` (ADR-0025) is such a method of the prelude `portable/prelude/arena.wj`.

use super::{items, Lowerer, PResult};
use crate::codegen::portable::env::{base_name, impl_method_name, FnSig, ItemEnv, LentPlace};
use crate::codegen::portable::ir::*;
use crate::codegen::portable::ty::Ty;
use crate::codegen::portable::visit;
use crate::parser::{Expression, FunctionDecl, Item, Statement};
use std::collections::{BTreeMap, HashMap};

/// The place of every method declared `-> &mut T`, or why it has none (reported where it is called).
pub(super) fn lent_places(
    env: &ItemEnv,
    items: &[&Item],
) -> HashMap<(String, String), PResult<LentPlace>> {
    let mut places = HashMap::new();
    for item in items {
        let Item::Impl { block, .. } = item else {
            continue;
        };
        let outer = items::tparams_names(&block.type_params);
        let owner = base_name(&block.type_name).to_string();
        for f in &block.functions {
            let key = (
                owner.clone(),
                impl_method_name(block, &f.name, &env.aliases),
            );
            if env
                .methods
                .get(&key)
                .is_some_and(|sig| sig.lends && sig.recv.is_some())
            {
                let place = lent_place(env, f, &env.methods[&key], &owner, &outer);
                places.insert(key, place);
            }
        }
    }
    places
}

/// The place the body of `decl` is: its only statement.
fn lent_place(
    env: &ItemEnv,
    decl: &FunctionDecl,
    sig: &FnSig,
    owner: &str,
    outer: &[String],
) -> PResult<LentPlace> {
    let mut lw = items::fn_lowerer(env, decl, Some(owner), outer);
    let refuse = |line: u32| Unsupported {
        what: format!(
            "`{owner}::{}` returns `&mut` and its body is more than the place it returns",
            decl.name
        ),
        line,
    };
    if !decl.type_params.is_empty() {
        return Err(refuse(0));
    }
    lw.push();
    lw.declare(
        SELF,
        Ty::Adt(
            owner.to_string(),
            outer.iter().map(|n| Ty::Param(n.clone())).collect(),
        ),
        true,
    );
    let params = sig
        .params
        .iter()
        .map(|(name, ty, _)| lw.declare(name, ty.clone(), true))
        .collect();
    let body = match decl.body.as_slice() {
        [Statement::Expression { expr, .. }]
        | [Statement::Return {
            value: Some(expr), ..
        }] => expr,
        _ => return Err(refuse(0)),
    };
    let mut place = lw.expr(body, None)?;
    if !place.is_place() || !is_plain(&mut place) {
        return Err(refuse(lw.line));
    }
    visit::types_in_expr(&mut place, &mut |t| *t = lw.resolve_final(t));
    Ok(LentPlace { params, place })
}

/// The receiver's name in every method.
const SELF: &str = "self";

/// Whether every part of `e` is an operand [`substitute`] reaches (no block, branch or closure, which have locals of their own).
fn is_plain(e: &mut PExpr) -> bool {
    let own_scope = matches!(
        &*e.kind,
        PK::Block(_) | PK::If { .. } | PK::Match { .. } | PK::Closure { .. } | PK::Try { .. }
    );
    !own_scope && visit::children_mut(&mut e.kind).into_iter().all(is_plain)
}

/// Replace each local of `with` by its value; counts the uses.
fn substitute(e: &mut PExpr, with: &mut BTreeMap<String, (PExpr, usize)>) {
    if let PK::Local(name) = &*e.kind {
        if let Some((value, uses)) = with.get_mut(name) {
            *uses += 1;
            *e = value.clone();
            return;
        }
    }
    visit::children_mut(&mut e.kind)
        .into_iter()
        .for_each(|c| substitute(c, with));
}

/// Whether evaluating `e` any number of times, in any order, is evaluating it once.
fn is_repeatable(e: &PExpr) -> bool {
    match &*e.kind {
        PK::Local(_)
        | PK::Int(_)
        | PK::Float(_)
        | PK::Bool(_)
        | PK::Str(_)
        | PK::Char(_)
        | PK::Unit => true,
        PK::Field(a, _) | PK::TupleIdx(a, _) | PK::Copy(a) | PK::Unary(_, a) | PK::Cast(a, _) => {
            is_repeatable(a)
        }
        PK::Index(a, b) | PK::Binary(_, a, b) => is_repeatable(a) && is_repeatable(b),
        _ => false,
    }
}

/// A call as an operand: the place it lends, not the borrow of it.
pub(super) fn value_of(call: PExpr) -> PExpr {
    match *call.kind {
        PK::BorrowMut(place) => place,
        kind => PExpr {
            kind: Box::new(kind),
            ..call
        },
    }
}

impl Lowerer<'_> {
    /// `recv.method(args)` of a method declared `-> &mut T`: the place its body names, as a borrow (`PK::BorrowMut`). `sig` and
    /// `targs` are the receiver's instantiation of the owner's generics `tparams`.
    pub(super) fn lent_call(
        &mut self,
        recv: PExpr,
        owner: &str,
        method: &str,
        sig: &FnSig,
        (tparams, targs): (&[String], &[Ty]),
        args: &[(Option<String>, &Expression)],
    ) -> PResult<PExpr> {
        let LentPlace { params, mut place } = match self
            .env
            .places
            .get(&(owner.to_string(), method.to_string()))
        {
            Some(place) => place.clone()?,
            None => {
                return self.err(format!(
                    "`{owner}::{method}` returns `&mut` and has no body to take the place from"
                ))
            }
        };
        // the body copies what it stores: the arguments themselves are only read
        let read = FnSig {
            params: sig
                .params
                .iter()
                .map(|(n, t, _)| (n.clone(), t.clone(), ParamMode::Ref))
                .collect(),
            ..sig.clone()
        };
        let (args, ty) = self.lower_args_sig(&read, args, None, true)?;
        let line = recv.line;
        visit::types_in_expr(&mut place, &mut |t| *t = t.subst(tparams, targs));
        let mut with: BTreeMap<String, (PExpr, usize)> = params
            .into_iter()
            .zip(args)
            .map(|(n, a)| (n, (a, 0)))
            .collect();
        with.insert(SELF.to_string(), (recv, 0));
        substitute(&mut place, &mut with);
        let once: Vec<&(PExpr, usize)> = with.values().filter(|(e, _)| !is_repeatable(e)).collect();
        if once.len() > 1 || once.iter().any(|(_, uses)| *uses != 1) {
            return self.err(format!("`{owner}::{method}` returns `&mut`: bind its receiver and arguments to variables first"));
        }
        place.ty = ty.clone();
        Ok(PExpr::new(ty, PK::BorrowMut(place.at(line))).at(line))
    }
}
