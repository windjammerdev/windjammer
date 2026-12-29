//! Expressions, assignments and effects of a loop unit (`lower.rs`), with the walker's semantics:
//! `ops::int_binary` (checked arithmetic in the result width, a literal adopting the other side's
//! width), `float_binary`, `cast`, `coerce` and `retag`. Anything outside the inline paths either
//! calls the walker's routine (`rt::int_op`) or refuses the loop.
//!
//! An `f32` value is in an `f32` register and `+ - * /` and the square root on it are the hardware's f32 operations, one
//! rounding each, as in the compiled program. The walker computes them on `f64` carriers and rounds once: the same
//! result for every operand (docs/design/interp-soundness/f32-scalars.md, "One rounding or two").

use super::lower::{Bind, Lo, Val, E};
use super::lower_rows::Row;
use super::rows;
use super::rt;
use super::kinds::{code, full_i64, int_ok, mutant, unsigned_repr, Class, Elem, Shape, Ty};
use crate::interpreter::int::IntTy;
use crate::interpreter::ops::compound_to_binary;
use crate::interpreter::value::{type_is_float, FloatTy, Value};
use crate::parser::{BinaryOp, CompoundOp, Expression, Literal, Statement, Type, UnaryOp};
use cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use cranelift_codegen::ir::{types, InstBuilder, MemFlags, Value as V};

fn is_cmp(op: BinaryOp) -> bool {
    matches!(op, BinaryOp::Eq | BinaryOp::Ne | BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge)
}

fn icc(op: BinaryOp, signed: bool) -> Option<IntCC> {
    Some(match (op, signed) {
        (BinaryOp::Eq, _) => IntCC::Equal,
        (BinaryOp::Ne, _) => IntCC::NotEqual,
        (BinaryOp::Lt, true) => IntCC::SignedLessThan,
        (BinaryOp::Le, true) => IntCC::SignedLessThanOrEqual,
        (BinaryOp::Gt, true) => IntCC::SignedGreaterThan,
        (BinaryOp::Ge, true) => IntCC::SignedGreaterThanOrEqual,
        (BinaryOp::Lt, false) => IntCC::UnsignedLessThan,
        (BinaryOp::Le, false) => IntCC::UnsignedLessThanOrEqual,
        (BinaryOp::Gt, false) => IntCC::UnsignedGreaterThan,
        (BinaryOp::Ge, false) => IntCC::UnsignedGreaterThanOrEqual,
        _ => return None,
    })
}

/// A place a statement stores to: a `Vec` element, a field of one, or a field of a struct local.
enum Target {
    Index(usize, Elem, Val),
    IndexField(
        usize,
        Shape,
        Val,
        &'static str,
        Option<(usize, &'static str)>,
    ),
    Field(usize, Shape, &'static str),
    /// `v[i].a.f`, `a` a struct field of the element: (slot, element shape, index, `a`, `f`, the index's variable).
    Nested(
        usize,
        Shape,
        Val,
        &'static str,
        &'static str,
        Option<(usize, &'static str)>,
    ),
}

impl Lo<'_, '_> {
    pub(super) fn k(&mut self, x: i64) -> V {
        self.b.ins().iconst(types::I64, x)
    }

    pub(super) fn cond(&mut self, e: E) -> Option<V> {
        let v = self.expr(e)?;
        (v.ty == Ty::Bool).then_some(v.v)
    }

    pub(super) fn expr(&mut self, e: E) -> Option<Val> {
        let r = self.expr_in(e);
        // a unit that computes any f32 value counts as an f32 unit (`f32units`; `lower_pass` holds its off switch)
        if matches!(r, Some(Val { ty: Ty::Flt(FloatTy::F32), .. })) {
            self.f32ops = true;
        }
        if r.is_none() {
            self.refused(|| format!("{e:?}"));
        }
        r
    }

    fn expr_in(&mut self, e: E) -> Option<Val> {
        Some(match e {
            Expression::Literal { value: Literal::Int(i), location } => match self.it.literal_width_at(location.as_ref()) {
                // a literal the compiled program types (`2_usize`) has that width in machine code too
                Some(t) if int_ok(t) => Val::of(self.k(*i), Ty::Int(t)),
                Some(_) => return None,
                None => self.literal(&Literal::Int(*i))?,
            },
            // a float literal the compiled program types `f32` is an f32 value (`Interpreter::float_literal` rounds it):
            // the constant is the walker's own value, so it is known rounded
            Expression::Literal { value: Literal::Float(f), location } => match self.it.float_literal_at(location.as_ref(), *f) {
                Value::Float(_, FloatTy::Lit) => self.literal(&Literal::Float(*f))?,
                Value::Float(c, FloatTy::F32) => {
                    // test-only mutant `f32nofold` (debug builds): the literal's f64 value, not rounded to f32
                    let x = self.b.ins().f32const(c as f32);
                    if mutant(self.it, "f32nofold") {
                        let w = self.b.ins().f64const(*f);
                        self.wide.insert(x, w);
                    }
                    Val::f32(x)
                }
                _ => return None,
            },
            Expression::Literal { value, .. } => self.literal(value)?,
            Expression::Identifier { name, .. } => match self.lookup(name)?.clone() {
                Bind::Var(id) => Val::of(self.b.use_var(self.vars[id].var), self.vars[id].ty),
                Bind::Handle(..) | Bind::Struct(_) => return None,
            },
            Expression::Binary { left, op: op @ (BinaryOp::And | BinaryOp::Or), right, .. } => self.logic(*op, left, right)?,
            Expression::Binary { left, op, right, .. } => match self.ovf_next(*op, left, right) {
                Some(v) => v,
                None => {
                    let (l, r) = (self.expr(left)?, self.expr(right)?);
                    self.binary(*op, l, r)?
                }
            },
            Expression::Unary { op, operand, .. } if !matches!(operand, Expression::Range { .. }) => self.unary(*op, operand)?,
            Expression::Cast { expr, type_, .. } => {
                let v = self.expr(expr)?;
                self.cast(v, type_)?
            }
            Expression::FieldAccess { object, field, .. } if self.struct_valued(object) => self.struct_field(object, field)?,
            Expression::Index { .. } | Expression::FieldAccess { .. } => {
                let t = self.target(e)?;
                self.load(&t)?
            }
            Expression::MethodCall { object, method, type_args: None, arguments, .. } if self.struct_valued(object) => {
                match self.inline_call(object, method, arguments)? {
                    super::lower_struct::Out::Scalar(v) => v,
                    super::lower_struct::Out::Struct(_) => return None,
                }
            }
            Expression::MethodCall { object, method, type_args: None, arguments, .. } if arguments.is_empty() => self.method(object, method)?,
            // a pure helper call, inlined (`inline_pure.rs`; unless `WJ_JIT_INLINE_PURE=0`)
            Expression::Call { .. } => self.pure_call(e)?,
            // `let c = match m.get(&k) { .. }`: a block whose only statement is the `match`
            Expression::Block { statements, .. } => match statements.as_slice() {
                [Statement::Match { value, arms, .. }] => self.map_match(value, arms, true)??,
                _ => return None,
            },
            _ => return None,
        })
    }

    fn literal(&mut self, l: &Literal) -> Option<Val> {
        Some(match l {
            Literal::Int(i) => Val { v: self.k(*i), ty: Ty::Int(IntTy::Lit), k: Some(*i), r32: false },
            Literal::IntSuffixed(i, suf) => match suf.as_str() {
                "f64" => Val::of(self.b.ins().f64const(*i as f64), Ty::Flt(FloatTy::F64)),
                // the walker's `*i as f32 as f64`: one rounding, done here
                "f32" => Val::f32(self.b.ins().f32const(*i as f32)),
                s => {
                    let t = IntTy::from_name(s).unwrap_or(IntTy::Lit);
                    if !int_ok(t) {
                        return None;
                    }
                    Val { v: self.k(*i), ty: Ty::Int(t), k: (t == IntTy::Lit).then_some(*i), r32: false }
                }
            },
            Literal::Float(f) => Val::of(self.b.ins().f64const(*f), Ty::Flt(FloatTy::Lit)),
            Literal::Bool(x) => Val::of(self.b.ins().iconst(types::I8, *x as i64), Ty::Bool),
            _ => return None,
        })
    }

    /// `&&` / `||`: the right side only when the left one does not decide.
    fn logic(&mut self, op: BinaryOp, left: E, right: E) -> Option<Val> {
        let l = self.cond(left)?;
        let (rhs, join) = (self.b.create_block(), self.b.create_block());
        self.b.append_block_param(join, types::I8);
        if op == BinaryOp::And {
            self.b.ins().brif(l, rhs, &[], join, &[l.into()]);
        } else {
            self.b.ins().brif(l, join, &[l.into()], rhs, &[]);
        }
        self.b.switch_to_block(rhs);
        self.b.seal_block(rhs);
        self.open_joins += 1;
        let r = self.cond(right)?;
        self.open_joins -= 1;
        self.b.ins().jump(join, &[r.into()]);
        self.b.switch_to_block(join);
        self.b.seal_block(join);
        Some(Val::of(self.b.block_params(join)[0], Ty::Bool))
    }

    /// The walker's `binary` on two scalars.
    pub(super) fn binary(&mut self, op: BinaryOp, l: Val, r: Val) -> Option<Val> {
        match (l.ty, r.ty) {
            (Ty::Int(_), Ty::Int(_)) if is_cmp(op) => self.int_cmp(op, l, r),
            (Ty::Int(_), Ty::Int(_)) => self.int_arith(op, l, r),
            // an f32 beside an f64 is not a program rustc accepts: left to the closure engine
            (Ty::Flt(FloatTy::F32), Ty::Flt(FloatTy::F64)) | (Ty::Flt(FloatTy::F64), Ty::Flt(FloatTy::F32)) => None,
            (Ty::Flt(a), Ty::Flt(b)) => self.flt(op, l, r, if a == FloatTy::Lit { b } else { a }),
            // an integer literal converts to f64 first, as `ops::binary` does (an f32 operation then rounds it as an operand)
            (Ty::Flt(a), Ty::Int(IntTy::Lit)) => {
                let y = Val::of(self.b.ins().fcvt_from_sint(types::F64, r.v), Ty::Flt(FloatTy::Lit));
                self.flt(op, l, y, a)
            }
            (Ty::Int(IntTy::Lit), Ty::Flt(b)) => {
                let x = Val::of(self.b.ins().fcvt_from_sint(types::F64, l.v), Ty::Flt(FloatTy::Lit));
                self.flt(op, x, r, b)
            }
            (Ty::Bool, Ty::Bool) => {
                let v = match op {
                    BinaryOp::BitAnd => self.b.ins().band(l.v, r.v),
                    BinaryOp::BitOr => self.b.ins().bor(l.v, r.v),
                    BinaryOp::BitXor => self.b.ins().bxor(l.v, r.v),
                    op => self.b.ins().icmp(icc(op, false)?, l.v, r.v),
                };
                Some(Val::of(v, Ty::Bool))
            }
            _ => None,
        }
    }

    /// The f32 nearest to the f64 `x` (`cvtsd2ss`, `fcvt`): the walker's `x as f32`, a NaN quieted. Test-only mutant
    /// `f32noround` (debug builds): rounded toward zero, so a result is one unit off whenever it should round up.
    fn narrow(&mut self, x: V) -> V {
        self.f32ops = true;
        let x = if mutant(self.it, "f32noround") {
            self.chop(x)
        } else {
            x
        };
        self.b.ins().fdemote(types::F32, x)
    }

    /// `x` with the mantissa bits an f32 has no room for cleared (test-only mutants).
    fn chop(&mut self, x: V) -> V {
        let flags = MemFlags::new();
        let b = self.b.ins().bitcast(types::I64, flags, x);
        let b = self.b.ins().band_imm(b, !0x1fff_ffff);
        self.b.ins().bitcast(types::F64, flags, b)
    }

    /// The f32 an f64 value moves to where a NaN is kept as it is (`value::carrier_to_f32_bits`: `coerce`, a method's
    /// result): the hardware narrowing, which quiets a signalling NaN, corrected by bits.
    fn narrow_exact(&mut self, x: V) -> V {
        let n = self.narrow(x);
        let flags = MemFlags::new();
        let b = self.b.ins().bitcast(types::I64, flags, x);
        // the quiet bit of the f64 (51) is the quiet bit of the f32 (22)
        let q = self.b.ins().ushr_imm(b, 29);
        let q = self.b.ins().ireduce(types::I32, q);
        let q = self.b.ins().band_imm(q, 0x0040_0000);
        let m = self.b.ins().bitcast(types::I32, flags, n);
        let low = self.b.ins().band_imm(m, 0x003f_ffff);
        let bare = self.b.ins().band_imm(m, !0x0040_0000);
        let fixed = self.b.ins().bor(bare, q);
        // a payload that lives only below the f32's mantissa becomes the default quiet NaN
        let empty = self.b.ins().icmp_imm(IntCC::Equal, low, 0);
        let fixed = self.b.ins().select(empty, m, fixed);
        let nan = self.b.ins().fcmp(FloatCC::Unordered, x, x);
        let r = self.b.ins().select(nan, fixed, m);
        self.b.ins().bitcast(types::F32, flags, r)
    }

    /// The walker's carrier of the f32 `x`, an f64 (`value::f32_bits_to_carrier`): the hardware widening, exact but for
    /// a signalling NaN, which it quiets and the carrier keeps (`quiet`: `x` is known not to be one).
    pub(super) fn carrier(&mut self, x: V, quiet: bool) -> V {
        let d = self.b.ins().fpromote(types::F64, x);
        if quiet {
            return d;
        }
        let flags = MemFlags::new();
        let (b, n) = (
            self.b.ins().bitcast(types::I64, flags, d),
            self.b.ins().bitcast(types::I32, flags, x),
        );
        let n = self.b.ins().uextend(types::I64, n);
        let q = self.b.ins().ishl_imm(n, 29);
        let q = self.b.ins().band_imm(q, 1i64 << 51);
        let bare = self.b.ins().band_imm(b, !(1i64 << 51));
        let fixed = self.b.ins().bor(bare, q);
        let nan = self.b.ins().fcmp(FloatCC::Unordered, x, x);
        let r = self.b.ins().select(nan, fixed, b);
        self.b.ins().bitcast(types::F64, flags, r)
    }

    /// Is the f64 `d` a carrier that narrowing gave exactly as `n` (`rowpack::f32_exact`; a signalling NaN is not)?
    pub(super) fn exact32(&mut self, d: V, n: V) -> V {
        let back = self.b.ins().fpromote(types::F64, n);
        let flags = MemFlags::new();
        let (a, b) = (
            self.b.ins().bitcast(types::I64, flags, back),
            self.b.ins().bitcast(types::I64, flags, d),
        );
        self.b.ins().icmp(IntCC::Equal, a, b)
    }

    /// Is the f32 `x` anything but a signalling NaN?
    pub(super) fn quiet32(&mut self, x: V) -> V {
        let n = self.b.ins().bitcast(types::I32, MemFlags::new(), x);
        let n = self.b.ins().band_imm(n, 0x7fff_ffff);
        let k = self.b.ins().iadd_imm(n, -0x7f80_0001);
        self.b
            .ins()
            .icmp_imm(IntCC::UnsignedGreaterThanOrEqual, k, 0x003f_ffff)
    }

    /// An operand of an f32 operation: an f32 as it is, an open literal's f64 rounded once (`ops::float_binary`).
    fn operand32(&mut self, x: Val) -> V {
        match x.ty {
            Ty::Flt(FloatTy::F32) => x.v,
            _ => self.narrow(x.v),
        }
    }

    /// Test-only mutants (debug builds): the f64 an f32 operation's operand has when nothing rounded it on the way
    /// (`Lo::wide`).
    fn wide32(&mut self, x: Val) -> V {
        match x.ty {
            Ty::Flt(FloatTy::F32) => match self.wide.get(&x.v) {
                Some(w) => *w,
                None => self.b.ins().fpromote(types::F64, x.v),
            },
            _ => x.v,
        }
    }

    /// One integer-to-f32 conversion: the walker's `i as f32`, a single rounding (never through f64, whose 53-bit
    /// rounding would come first).
    fn int_to_f32(&mut self, v: Val) -> Val {
        self.f32ops = true;
        // test-only mutant `f32cast` (debug builds): through f64, which rounds twice
        if mutant(self.it, "f32cast") {
            let wide = match v.ty {
                Ty::Int(t) if unsigned_repr(t) => self.b.ins().fcvt_from_uint(types::F64, v.v),
                _ => self.b.ins().fcvt_from_sint(types::F64, v.v),
            };
            return Val::f32(self.narrow(wide));
        }
        let n = match v.ty {
            Ty::Int(t) if unsigned_repr(t) => self.b.ins().fcvt_from_uint(types::F32, v.v),
            _ => self.b.ins().fcvt_from_sint(types::F32, v.v),
        };
        Val::f32(n)
    }

    /// `ops::float_binary` at result type `t`. An f32 operation rounds an open literal operand to f32 and is then the
    /// hardware's f32 operation (docs/design/interp-soundness/f32-scalars.md).
    fn flt(&mut self, op: BinaryOp, x: Val, y: Val, t: FloatTy) -> Option<Val> {
        if t == FloatTy::F32 {
            self.f32ops = true;
            // test-only mutants (debug builds), each a way to do the math in f64. `f32endround`: an expression's
            // operations are f64 ones, rounded once where a variable or a cell takes the value; `f32litcmp`,
            // `f32operand`: a literal operand of a comparison / of arithmetic is not rounded first; `f32nofold`: nor is a
            // literal the compiled program types f32
            let m = |n: &str| mutant(self.it, n);
            let keep = m("f32endround");
            if keep
                || m("f32nofold")
                || (is_cmp(op) && m("f32litcmp"))
                || (!is_cmp(op) && m("f32operand"))
            {
                let (a, b) = (self.wide32(x), self.wide32(y));
                let r = self.float_op(op, a, b)?;
                if r.ty == Ty::Bool {
                    return Some(r);
                }
                let n = self.b.ins().fdemote(types::F32, r.v);
                if keep {
                    self.wide.insert(n, r.v);
                }
                return Some(Val::f32(n));
            }
        }
        let (a, b) = if t == FloatTy::F32 {
            (self.operand32(x), self.operand32(y))
        } else {
            (x.v, y.v)
        };
        if t == FloatTy::F32 && op == BinaryOp::Mod {
            // the remainder of two f32s is an f32: computed on the carriers, as the walker does
            let (a, b) = (
                self.b.ins().fpromote(types::F64, a),
                self.b.ins().fpromote(types::F64, b),
            );
            let r = self.float_op(op, a, b)?;
            return Some(Val::f32(self.narrow(r.v)));
        }
        let mut r = self.float_op(op, a, b)?;
        if let (Ty::Flt(_), FloatTy::F32) = (r.ty, t) {
            r = Val::f32(r.v);
            if mutant(self.it, "f32noround") {
                // the result in f64, rounded toward zero instead of to the nearest f32
                let (a, b) = (
                    self.b.ins().fpromote(types::F64, a),
                    self.b.ins().fpromote(types::F64, b),
                );
                let w = self.float_op(op, a, b)?;
                r = Val::f32(self.narrow(w.v));
            }
        }
        Some(if r.ty == Ty::Bool {
            r
        } else {
            Val {
                ty: Ty::Flt(t),
                ..r
            }
        })
    }

    /// `x op y` on two floats of one width (a comparison gives a bool).
    fn float_op(&mut self, op: BinaryOp, x: V, y: V) -> Option<Val> {
        let cc = match op {
            BinaryOp::Eq => Some(FloatCC::Equal),
            BinaryOp::Ne if mutant(self.it, "nan") => Some(FloatCC::OrderedNotEqual),
            BinaryOp::Ne => Some(FloatCC::NotEqual),
            BinaryOp::Lt => Some(FloatCC::LessThan),
            BinaryOp::Le => Some(FloatCC::LessThanOrEqual),
            BinaryOp::Gt => Some(FloatCC::GreaterThan),
            BinaryOp::Ge => Some(FloatCC::GreaterThanOrEqual),
            _ => None,
        };
        if let Some(cc) = cc {
            return Some(Val::of(self.b.ins().fcmp(cc, x, y), Ty::Bool));
        }
        let v = match op {
            BinaryOp::Add => self.b.ins().fadd(x, y),
            BinaryOp::Sub => self.b.ins().fsub(x, y),
            BinaryOp::Mul => self.b.ins().fmul(x, y),
            BinaryOp::Div => self.b.ins().fdiv(x, y),
            BinaryOp::Mod => self.call("fmod", rt::fmod as *const () as usize, &[x, y], true, false),
            _ => return None,
        };
        Some(Val::of(v, Ty::Flt(FloatTy::F64)))
    }

    /// Integer comparison of the walker's `i128` values.
    fn int_cmp(&mut self, op: BinaryOp, a: Val, b: Val) -> Option<Val> {
        let (Ty::Int(ta), Ty::Int(tb)) = (a.ty, b.ty) else { return None };
        let (ua, ub) = (unsigned_repr(ta), unsigned_repr(tb));
        if ua == ub {
            return Some(Val::of(self.b.ins().icmp(icc(op, !ua)?, a.v, b.v), Ty::Bool));
        }
        // one side signed: when it is negative it is below every unsigned value
        let (s, s_left) = if ua { (b.v, false) } else { (a.v, true) };
        let when_neg = match op {
            BinaryOp::Eq => false,
            BinaryOp::Ne => true,
            BinaryOp::Lt | BinaryOp::Le => s_left,
            _ => !s_left,
        };
        let neg = self.b.ins().icmp_imm(IntCC::SignedLessThan, s, 0);
        let u = self.b.ins().icmp(icc(op, false)?, a.v, b.v);
        let k = self.b.ins().iconst(types::I8, when_neg as i64);
        Some(Val::of(self.b.ins().select(neg, k, u), Ty::Bool))
    }

    /// Leave unless `r` is in the range of `t` (widths narrower than 64 bits).
    fn range(&mut self, r: V, t: IntTy) {
        if full_i64(t) || unsigned_repr(t) || mutant(self.it, "range") {
            return;
        }
        let lo = self.b.ins().icmp_imm(IntCC::SignedLessThan, r, t.min() as i64);
        let hi = self.b.ins().icmp_imm(IntCC::SignedGreaterThan, r, t.max() as i64);
        let bad = self.b.ins().bor(lo, hi);
        self.bail_if(bad);
    }

    /// `ops::int_binary` for `+ - * / % & | ^`.
    fn int_arith(&mut self, op: BinaryOp, a: Val, b: Val) -> Option<Val> {
        let (Ty::Int(ta), Ty::Int(tb)) = (a.ty, b.ty) else { return None };
        let opi = rt::OPS.iter().position(|o| *o == op)?;
        let t = IntTy::unify(ta, tb);
        let (x, y) = (a.v, b.v);
        let bitwise = matches!(op, BinaryOp::BitAnd | BinaryOp::BitOr | BinaryOp::BitXor);
        if !unsigned_repr(ta) && !unsigned_repr(tb) {
            let r = match op {
                BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul => {
                    let (r, of) = match op {
                        BinaryOp::Add => self.b.ins().sadd_overflow(x, y),
                        BinaryOp::Sub => self.b.ins().ssub_overflow(x, y),
                        _ => self.b.ins().smul_overflow(x, y),
                    };
                    if !mutant(self.it, "overflow") {
                        self.bail_if(of);
                    }
                    r
                }
                BinaryOp::Div | BinaryOp::Mod => {
                    // a divisor known at compile time (`Val.k`: only a literal, or its negation) needs a guard only when it can trap
                    if b.k.is_none_or(|c| c == 0) {
                        let z = self.b.ins().icmp_imm(IntCC::Equal, y, 0);
                        if !mutant(self.it, "divzero") {
                            self.bail_if(z);
                        }
                    }
                    if b.k.is_none_or(|c| c == -1) {
                        let m = self.b.ins().icmp_imm(IntCC::Equal, x, i64::MIN);
                        let n = self.b.ins().icmp_imm(IntCC::Equal, y, -1);
                        let both = self.b.ins().band(m, n);
                        self.bail_if(both);
                    }
                    if op == BinaryOp::Div {
                        self.b.ins().sdiv(x, y)
                    } else {
                        self.b.ins().srem(x, y)
                    }
                }
                BinaryOp::BitAnd => self.b.ins().band(x, y),
                BinaryOp::BitOr => self.b.ins().bor(x, y),
                _ => self.b.ins().bxor(x, y),
            };
            if !bitwise {
                self.range(r, t);
            }
            return Some(Val::of(r, Ty::Int(t)));
        }
        let nonneg = |v: &Val, t: IntTy| unsigned_repr(t) || (t == IntTy::Lit && v.k.is_some_and(|k| k >= 0));
        if nonneg(&a, ta) && nonneg(&b, tb) {
            // both values are in 0..=u64::MAX and so is every result that fits `u64`/`usize`
            let r = match op {
                BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul => {
                    let (r, of) = match op {
                        BinaryOp::Add => self.b.ins().uadd_overflow(x, y),
                        BinaryOp::Sub => self.b.ins().usub_overflow(x, y),
                        _ => self.b.ins().umul_overflow(x, y),
                    };
                    self.bail_if(of);
                    r
                }
                BinaryOp::Div | BinaryOp::Mod => {
                    if b.k.is_none_or(|c| c == 0) {
                        let z = self.b.ins().icmp_imm(IntCC::Equal, y, 0);
                        self.bail_if(z);
                    }
                    if op == BinaryOp::Div {
                        self.b.ins().udiv(x, y)
                    } else {
                        self.b.ins().urem(x, y)
                    }
                }
                BinaryOp::BitAnd => self.b.ins().band(x, y),
                BinaryOp::BitOr => self.b.ins().bor(x, y),
                _ => self.b.ins().bxor(x, y),
            };
            return Some(Val::of(r, Ty::Int(t)));
        }
        // any other width combination: the walker's routine
        let args = [opi as i64, code(a.ty), code(b.ty), code(Ty::Int(t))].map(|c| self.k(c));
        let r = self.call("int_op", rt::int_op as *const () as usize, &[args[0], x, args[1], y, args[2], args[3]], false, true);
        Some(Val::of(r, Ty::Int(t)))
    }

    fn unary(&mut self, op: UnaryOp, operand: E) -> Option<Val> {
        match op {
            UnaryOp::Neg => {
                let v = self.expr(operand)?;
                match v.ty {
                    Ty::Int(t) if unsigned_repr(t) => {
                        let nz = self.b.ins().icmp_imm(IntCC::NotEqual, v.v, 0);
                        self.bail_if(nz);
                        Some(v)
                    }
                    Ty::Int(t) => {
                        let m = self.b.ins().icmp_imm(IntCC::Equal, v.v, i64::MIN);
                        self.bail_if(m);
                        let r = self.b.ins().ineg(v.v);
                        self.range(r, t);
                        Some(Val { v: r, ty: v.ty, k: v.k.and_then(i64::checked_neg), r32: false })
                    }
                    // the walker's `-f`: no rounding; the sign flip of a rounded value is rounded
                    Ty::Flt(_) => Some(Val { v: self.b.ins().fneg(v.v), ty: v.ty, k: None, r32: v.r32 }),
                    Ty::Bool => None,
                }
            }
            UnaryOp::Not => {
                let v = self.expr(operand)?;
                let r = match v.ty {
                    Ty::Bool => self.b.ins().bxor_imm(v.v, 1),
                    Ty::Int(t) if t.signed() || unsigned_repr(t) => self.b.ins().bnot(v.v),
                    Ty::Int(t) => self.b.ins().bxor_imm(v.v, t.max() as i64),
                    Ty::Flt(_) => return None,
                };
                Some(Val::of(r, v.ty))
            }
            UnaryOp::Deref | UnaryOp::Ref => self.expr(operand),
            UnaryOp::MutRef => None,
        }
    }

    /// The walker's `as`.
    fn cast(&mut self, v: Val, ty: &Type) -> Option<Val> {
        let ty = self.it.resolve_alias(ty).clone();
        if matches!(ty, Type::Reference(_) | Type::MutableReference(_)) {
            return None;
        }
        if let Some(t) = IntTy::from_type(&ty) {
            if !int_ok(t) || t == IntTy::Lit {
                return None;
            }
            let r = match v.ty {
                Ty::Int(_) if t.bits() == 64 => v.v,
                Ty::Int(_) => {
                    let narrow = types::Type::int(t.bits() as u16)?;
                    let r = self.b.ins().ireduce(narrow, v.v);
                    if t.signed() {
                        self.b.ins().sextend(types::I64, r)
                    } else {
                        self.b.ins().uextend(types::I64, r)
                    }
                }
                Ty::Flt(_) if unsigned_repr(t) => self.b.ins().fcvt_to_uint_sat(types::I64, v.v),
                Ty::Flt(_) if full_i64(t) => self.b.ins().fcvt_to_sint_sat(types::I64, v.v),
                Ty::Flt(_) if t.signed() => {
                    let s = self.b.ins().fcvt_to_sint_sat(types::I64, v.v);
                    let (lo, hi) = (self.k(t.min() as i64), self.k(t.max() as i64));
                    let s = self.b.ins().smax(s, lo);
                    self.b.ins().smin(s, hi)
                }
                Ty::Flt(_) => {
                    let u = self.b.ins().fcvt_to_uint_sat(types::I64, v.v);
                    let hi = self.k(t.max() as i64);
                    self.b.ins().umin(u, hi)
                }
                Ty::Bool => self.b.ins().uextend(types::I64, v.v),
            };
            return Some(Val::of(r, Ty::Int(t)));
        }
        match type_is_float(&ty) {
            Some(FloatTy::F64) => {
                let r = match v.ty {
                    Ty::Int(t) if unsigned_repr(t) => self.b.ins().fcvt_from_uint(types::F64, v.v),
                    Ty::Int(_) => self.b.ins().fcvt_from_sint(types::F64, v.v),
                    // `f32 as f64`: the hardware widening (exact; a NaN gets the quiet bit)
                    Ty::Flt(FloatTy::F32) => {
                        self.f32ops = true;
                        self.wide32(v)
                    }
                    Ty::Flt(_) => v.v,
                    Ty::Bool => return None,
                };
                Some(Val::of(r, Ty::Flt(FloatTy::F64)))
            }
            Some(FloatTy::F32) => Some(match v.ty {
                Ty::Int(_) => self.int_to_f32(v),
                // `f32 as f32` is the identity
                Ty::Flt(FloatTy::F32) => v,
                // an f64 or an open literal narrows with the hardware rounding (a NaN is quieted)
                Ty::Flt(_) => Val::f32(self.narrow(v.v)),
                Ty::Bool => return None,
            }),
            _ => None,
        }
    }

    /// The walker's `coerce` of a `let x: T = v`.
    pub(super) fn coerce(&mut self, v: Val, ty: &Type) -> Option<Val> {
        let ty = self.it.resolve_alias(ty).clone();
        if matches!(ty, Type::Reference(_) | Type::MutableReference(_)) {
            return None;
        }
        if let Some(t) = IntTy::from_type(&ty) {
            if !int_ok(t) {
                return None;
            }
            return Some(match v.ty {
                // a literal must fit (a negative one wraps into a 64-bit unsigned width)
                Ty::Int(IntTy::Lit) => {
                    self.range(v.v, t);
                    Val::of(v.v, Ty::Int(t))
                }
                // another width is relabelled as is: the value must be representable
                Ty::Int(s) => {
                    if unsigned_repr(s) != unsigned_repr(t) {
                        let neg = self.b.ins().icmp_imm(IntCC::SignedLessThan, v.v, 0);
                        self.bail_if(neg);
                    }
                    Val::of(v.v, Ty::Int(t))
                }
                _ => v,
            });
        }
        match type_is_float(&ty) {
            Some(FloatTy::F64) => Some(match v.ty {
                Ty::Int(IntTy::Lit) => Val::of(
                    self.b.ins().fcvt_from_sint(types::F64, v.v),
                    Ty::Flt(FloatTy::F64),
                ),
                // the walker relabels the carrier
                Ty::Flt(FloatTy::F32) => Val::of(self.carrier(v.v, v.r32), Ty::Flt(FloatTy::F64)),
                Ty::Flt(_) => Val::of(v.v, Ty::Flt(FloatTy::F64)),
                _ => v,
            }),
            // `coerce` to f32: an integer literal converts once; a float is rounded, a NaN kept (`round_f32_carrier`)
            Some(FloatTy::F32) => Some(match v.ty {
                Ty::Int(IntTy::Lit) => self.int_to_f32(v),
                Ty::Flt(FloatTy::F32) => v,
                // a literal is no NaN; an open expression may be one, which `coerce` keeps
                Ty::Flt(_) => Val::of(self.narrow_exact(v.v), Ty::Flt(FloatTy::F32)),
                _ => v,
            }),
            Some(_) => None,
            None if ty == Type::Bool => Some(v),
            None => None,
        }
    }

    /// The walker's `retag` of `x = v` where `x` has type `old`: a literal keeps the old width.
    fn retag(&mut self, old: Ty, v: Val) -> Option<Val> {
        Some(match (old, v.ty) {
            (Ty::Int(ot), Ty::Int(IntTy::Lit)) if ot != IntTy::Lit => {
                // a literal that does not fit stays a literal: that is the closure engine's
                if mutant(self.it, "retag") {
                } else if unsigned_repr(ot) {
                    let neg = self.b.ins().icmp_imm(IntCC::SignedLessThan, v.v, 0);
                    self.bail_if(neg);
                } else {
                    self.range(v.v, ot);
                }
                Val::of(v.v, Ty::Int(ot))
            }
            // a literal assigned to an f32 place is rounded to f32 (`n as f32 as f64`); an integer literal converts once
            (Ty::Flt(FloatTy::F32), Ty::Flt(FloatTy::Lit)) => Val::f32(self.narrow(v.v)),
            (Ty::Flt(FloatTy::F32), Ty::Int(IntTy::Lit)) => self.int_to_f32(v),
            (Ty::Flt(ot), Ty::Flt(FloatTy::Lit)) => Val::of(v.v, Ty::Flt(ot)),
            (Ty::Flt(ot), Ty::Int(IntTy::Lit)) => Val::of(self.b.ins().fcvt_from_sint(types::F64, v.v), Ty::Flt(ot)),
            _ => v,
        })
    }

    /// `x.len()` of a `Vec` local; `sqrt`/`abs`/`floor`/`ceil`/`trunc`/`round` of a float.
    fn method(&mut self, object: E, method: &str) -> Option<Val> {
        if method == "len" {
            let Expression::Identifier { name, .. } = object else { return None };
            let Bind::Handle(slot, Class::Vec(_)) = self.lookup(name)?.clone() else { return None };
            let s = self.k(slot as i64);
            let r = self.call("len", rt::len as *const () as usize, &[s], false, true);
            self.ovf_lencall = Some(object); // a `Vec`'s own length, at most `isize::MAX` (`ovf_elide.rs`)
            return Some(Val::of(r, Ty::Int(IntTy::Usize)));
        }
        let v = self.expr(object)?;
        let Ty::Flt(t) = v.ty else { return None };
        let f32 = t == FloatTy::F32;
        let r = match method {
            "sqrt" => self.b.ins().sqrt(v.v),
            "abs" => {
                return Some(Val {
                    v: self.b.ins().fabs(v.v),
                    ty: v.ty,
                    k: None,
                    r32: v.r32,
                })
            }
            "floor" => self.b.ins().floor(v.v),
            "ceil" => self.b.ins().ceil(v.v),
            "trunc" => self.b.ins().trunc(v.v),
            // test-only mutant `f32nearest` (debug builds): ties to even, where `round` is half away from zero
            "round" if f32 && mutant(self.it, "f32nearest") => self.b.ins().nearest(v.v),
            "round" => {
                let x = if f32 { self.carrier(v.v, v.r32) } else { v.v };
                let r = self.call("round", rt::round as *const () as usize, &[x], true, false);
                // the walker's `fl`: the f64 function of the carrier, rounded to f32 with a NaN kept
                if f32 {
                    return Some(Val::of(self.narrow_exact(r), v.ty));
                }
                r
            }
            _ => return None,
        };
        // an f32 `sqrt` rounds once, as the walker's f64 one and its rounding do (f32-scalars.md); the others are exact
        Some(Val {
            v: r,
            ty: v.ty,
            k: None,
            r32: f32,
        })
    }

    /// An expression statement: `v.push(x)` on a `Vec` local, `m.insert(k, x)` on a map local.
    pub(super) fn effect(&mut self, e: E) -> Option<()> {
        if let Some(r) = self.map_insert(e) {
            return r;
        }
        let Expression::MethodCall { object: Expression::Identifier { name, .. }, method, type_args: None, arguments, .. } = e else { return None };
        let [(None, arg)] = arguments.as_slice() else { return None };
        if method != "push" {
            return None;
        }
        let Bind::Handle(slot, Class::Vec(_)) = self.lookup(name)?.clone() else { return None };
        let x = self.expr(arg)?;
        let bits = self.to_bits(x.v, x.ty);
        let inline = self.pushfunnel && self.loops.last().is_some_and(|l| l.push_ok) && !self.it.fast_off("pushinl");
        let size = if inline { rt::push_elem(x.ty) } else { None };
        let s = self.k(slot as i64);
        let Some(size) = size else {
            let t = self.k(code(x.ty));
            self.call("push", rt::push as *const () as usize, &[s, bits, t], false, true);
            return Some(());
        };
        // Inline push (docs/design/interp-soundness/pushlen.md): the record armed for this vector with room left takes
        // the element and the pending length; anything else goes to the helper, which flushes, pushes and arms.
        let flags = cranelift_codegen::ir::MemFlags::trusted();
        let key = self.b.ins().load(types::I64, flags, self.ctx, rt::PK);
        let plen = self.b.ins().load(types::I64, flags, self.ctx, rt::PLEN);
        let pcap = self.b.ins().load(types::I64, flags, self.ctx, rt::PCAP);
        let same = self.b.ins().icmp_imm(IntCC::Equal, key, rt::view_key(slot, x.ty));
        let room = self.b.ins().icmp(IntCC::UnsignedLessThan, plen, pcap);
        let hit = self.b.ins().band(same, room);
        let (fast, slow, join) = (self.b.create_block(), self.b.create_block(), self.b.create_block());
        self.b.ins().brif(hit, fast, &[], slow, &[]);
        self.b.switch_to_block(fast);
        self.b.seal_block(fast);
        let ptr = self.b.ins().load(types::I64, flags, self.ctx, rt::PPTR);
        let off = self.b.ins().imul_imm(plen, size);
        let addr = self.b.ins().iadd(ptr, off);
        if size == 1 {
            let nz = self.b.ins().icmp_imm(IntCC::NotEqual, bits, 0);
            let nz = self.b.ins().uextend(types::I64, nz);
            self.b.ins().istore8(flags, nz, addr, 0);
        } else {
            let e = self.element(x, bits);
            self.b.ins().store(flags, e, addr, 0);
        }
        let n = self.b.ins().iadd_imm(plen, 1);
        self.b.ins().store(flags, n, self.ctx, rt::PLEN);
        self.b.ins().jump(join, &[]);
        self.b.switch_to_block(slow);
        self.b.seal_block(slow);
        let t = self.k(code(x.ty) | rt::ARM_PUSH);
        // `rt::push` flushes the pending length itself (no flush check emitted before this call)
        let funnel = std::mem::replace(&mut self.pushfunnel, false);
        self.call("push", rt::push as *const () as usize, &[s, bits, t], false, true);
        self.pushfunnel = funnel;
        self.b.ins().jump(join, &[]);
        self.b.switch_to_block(join);
        self.b.seal_block(join);
        Some(())
    }

    /// The variable an index expression names, when it is one.
    fn index_var(&self, index: E) -> Option<(usize, &'static str)> {
        match index {
            Expression::Identifier { name, .. } => match self.lookup(name) {
                Some(Bind::Var(id)) => Some((*id, name.as_str())),
                _ => None,
            },
            _ => None,
        }
    }

    /// `v[i]`, `v[i].f` or `s.f` on locals holding a `Vec` / struct.
    fn target(&mut self, e: E) -> Option<Target> {
        let handle = |lo: &Self, e: E| match e {
            Expression::Identifier { name, .. } => match lo.lookup(name)? {
                Bind::Handle(slot, c) => Some((*slot, c.clone())),
                _ => None,
            },
            _ => None,
        };
        Some(match e {
            Expression::Index { object, index, .. } => {
                let (slot, Class::Vec(elem)) = handle(self, object)? else { return None };
                let i = self.expr(index)?;
                matches!(i.ty, Ty::Int(_)).then_some(())?;
                Target::Index(slot, elem, i)
            }
            Expression::FieldAccess { object: Expression::FieldAccess { object: Expression::Index { object, index, .. }, field: outer, .. }, field, .. } => {
                let (slot, Class::Vec(Elem::Struct(shape))) = handle(self, object)? else { return None };
                shape.nested_field(outer, field)?;
                let i = self.expr(index)?;
                matches!(i.ty, Ty::Int(_)).then_some(())?;
                let var = self.index_var(index);
                Target::Nested(slot, shape, i, outer.as_str(), field.as_str(), var)
            }
            Expression::FieldAccess { object: Expression::Index { object, index, .. }, field, .. } => {
                let (slot, Class::Vec(Elem::Struct(shape))) = handle(self, object)? else { return None };
                let i = self.expr(index)?;
                matches!(i.ty, Ty::Int(_)).then_some(())?;
                let var = self.index_var(index);
                Target::IndexField(slot, shape, i, field.as_str(), var)
            }
            Expression::FieldAccess { object, field, .. } => {
                let (slot, Class::Struct(shape)) = handle(self, object)? else { return None };
                Target::Field(slot, shape, field.as_str())
            }
            _ => return None,
        })
    }

    /// Read a target (its type is the one seen at entry; another one leaves the loop).
    fn load(&mut self, t: &Target) -> Option<Val> {
        let (r, ty) = match t {
            Target::Index(slot, Elem::Scalar(ty), i) => {
                let a = [*slot as i64, code(i.ty), code(*ty)].map(|c| self.k(c));
                let helper = |lo: &mut Self| lo.call("index_get", rt::index_get as *const () as usize, &[a[0], i.v, a[1], a[2]], false, true);
                match rt::view_elem(*ty) {
                    Some(size) if !self.it.fast_off("packedread") => {
                        self.f32ops |= *ty == Ty::Flt(FloatTy::F32);
                        return Some(Val::of(self.view_load(*slot, i, *ty, size, helper), *ty));
                    }
                    _ => (helper(self), *ty),
                }
            }
            Target::IndexField(slot, shape, i, f, var) => {
                let (hint, ty) = shape.field(f)?;
                let id = shape.fields[hint].0.as_ptr() as i64;
                // the helper's value is whatever the walker holds: a cell that holds no f32 leaves the loop (`kinds::bits`);
                // its arguments are made where it is called, so an access through a view carries none of them
                let helper = |lo: &mut Self| {
                    let a = [
                        *slot as i64,
                        code(i.ty),
                        f.as_ptr() as i64,
                        f.len() as i64,
                        hint as i64,
                        id,
                        code(ty),
                    ]
                    .map(|c| lo.k(c));
                    Some(lo.call(
                        "index_field_get",
                        rt::index_field_get as *const () as usize,
                        &[a[0], i.v, a[1], a[2], a[3], a[4], a[5], a[6]],
                        false,
                        true,
                    ))
                };
                let row = Row {
                    slot: *slot,
                    shape,
                    hint,
                    ty,
                    index: *var,
                    nest: None,
                };
                if self.row_ok(&row) {
                    return self.row_value(&row, i, helper);
                }
                (helper(self)?, ty)
            }
            Target::Nested(slot, shape, i, outer, f, var) => {
                let (j, hint, ty) = shape.nested_field(outer, f)?;
                let idx = self.row_shape(*slot, shape);
                let plan = &*self.row_shapes[idx].1 as *const rows::RowPlan as i64;
                let helper = |lo: &mut Self| {
                    let a = [
                        *slot as i64,
                        code(i.ty),
                        plan,
                        j as i64,
                        hint as i64,
                        code(ty),
                    ]
                    .map(|c| lo.k(c));
                    Some(lo.call(
                        "index_nested_get",
                        rt::index_nested_get as *const () as usize,
                        &[a[0], i.v, a[1], a[2], a[3], a[4], a[5]],
                        false,
                        true,
                    ))
                };
                let row = Row {
                    slot: *slot,
                    shape,
                    hint: self.nested_hint(shape, j, hint),
                    ty,
                    index: *var,
                    nest: Some(j),
                };
                if self.row_ok(&row) {
                    return self.row_value(&row, i, helper);
                }
                (helper(self)?, ty)
            }
            Target::Field(slot, shape, f) => {
                let (hint, ty) = shape.field(f)?;
                let id = shape.fields[hint].0.as_ptr() as i64;
                let a = [*slot as i64, f.as_ptr() as i64, f.len() as i64, hint as i64, id, code(ty)].map(|c| self.k(c));
                (self.call("field_get", rt::field_get as *const () as usize, &a, false, true), ty)
            }
            _ => return None,
        };
        self.f32ops |= ty == Ty::Flt(FloatTy::F32);
        Some(Val::of(self.from_bits(r, ty), ty))
    }

    /// `row`'s field of element `i`, through its view (`lower_rows.rs`). An f32 cell is used as it is loaded: no rounding
    /// (the counter `f32cellround`; docs/design/interp-soundness/f32-cell-rounded.md).
    fn row_value(
        &mut self,
        row: &Row,
        i: &Val,
        helper: impl FnOnce(&mut Self) -> Option<V>,
    ) -> Option<Val> {
        let mut v = self.row_load(row, i, helper)?;
        let f32 = row.ty == Ty::Flt(FloatTy::F32);
        self.f32ops |= f32;
        self.f32cell |= f32 && !self.it.fast_off("f32cellround");
        // test-only mutant `f32cellf64` (debug builds): an f64 cell read as an f32 one
        if row.ty == Ty::Flt(FloatTy::F64) && mutant(self.it, "f32cellf64") {
            let n = self.b.ins().fdemote(types::F32, v);
            v = self.b.ins().fpromote(types::F64, n);
        }
        Some(Val::of(v, row.ty))
    }

    /// Test-only mutants (debug builds): the f64 `x` as an f32, rounded toward zero.
    pub(super) fn chopped(&mut self, x: V) -> V {
        let x = self.chop(x);
        self.b.ins().fdemote(types::F32, x)
    }

    /// The position of `v[i].a.f`'s cell in `a`'s field array (`a` = `shape.nested[j]`).
    fn nested_hint(&self, shape: &Shape, j: usize, hint: usize) -> usize {
        // test-only mutant `nestpath` (debug builds): the view reaches the next field of the nested struct
        if mutant(self.it, "nestpath") {
            return (hint + 1) % shape.nested[j].1.fields.len();
        }
        hint
    }

    /// `=` (the helper `retag`s) of `x` into a target.
    fn store(&mut self, t: &Target, x: Val) -> Option<()> {
        self.f32ops |= x.ty == Ty::Flt(FloatTy::F32);
        // the value and its type as a helper takes them
        let (xv, xty) = (x.v, x.ty);
        let arg = |lo: &mut Self| {
            let bits = lo.to_bits(xv, xty);
            (bits, lo.k(code(xty)))
        };
        match t {
            Target::Index(slot, _, i) => {
                let (bits, xt) = arg(self);
                match rt::view_elem(x.ty) {
                    Some(size) => self.view_store(*slot, i, x, bits, size),
                    None => {
                        let a = [*slot as i64, code(i.ty)].map(|c| self.k(c));
                        self.call(
                            "index_set",
                            rt::index_set as *const () as usize,
                            &[a[0], i.v, a[1], bits, xt],
                            false,
                            true,
                        );
                    }
                }
            }
            Target::IndexField(slot, shape, i, f, var) => {
                let hint = shape.fields.iter().position(|(n, _)| &**n == *f)?;
                let id = shape.fields[hint].0.as_ptr() as i64;
                let helper = |lo: &mut Self| {
                    let (bits, xt) = arg(lo);
                    let a = [
                        *slot as i64,
                        code(i.ty),
                        f.as_ptr() as i64,
                        f.len() as i64,
                        hint as i64,
                        id,
                    ]
                    .map(|c| lo.k(c));
                    lo.call(
                        "index_field_set",
                        rt::index_field_set as *const () as usize,
                        &[a[0], i.v, a[1], a[2], a[3], a[4], a[5], bits, xt],
                        false,
                        true,
                    );
                };
                match shape.fields[hint].1.map(|ty| Row {
                    slot: *slot,
                    shape,
                    hint,
                    ty,
                    index: *var,
                    nest: None,
                }) {
                    Some(row) if self.row_store_ok(&row, x.ty) => {
                        self.row_store(&row, i, x, helper)?
                    }
                    _ => helper(self),
                }
            }
            Target::Nested(slot, shape, i, outer, f, var) => {
                let (j, hint, ty) = shape.nested_field(outer, f)?;
                let idx = self.row_shape(*slot, shape);
                let plan = &*self.row_shapes[idx].1 as *const rows::RowPlan as i64;
                let helper = |lo: &mut Self| {
                    let (bits, xt) = arg(lo);
                    let a =
                        [*slot as i64, code(i.ty), plan, j as i64, hint as i64].map(|c| lo.k(c));
                    lo.call(
                        "index_nested_set",
                        rt::index_nested_set as *const () as usize,
                        &[a[0], i.v, a[1], a[2], a[3], a[4], bits, xt],
                        false,
                        true,
                    );
                };
                let row = Row {
                    slot: *slot,
                    shape,
                    hint: self.nested_hint(shape, j, hint),
                    ty,
                    index: *var,
                    nest: Some(j),
                };
                if self.row_store_ok(&row, x.ty) {
                    self.row_store(&row, i, x, helper)?
                } else {
                    helper(self)
                }
            }
            Target::Field(slot, shape, f) => {
                let hint = shape.fields.iter().position(|(n, _)| &**n == *f)?;
                let id = shape.fields[hint].0.as_ptr() as i64;
                let (bits, xt) = arg(self);
                let a = [
                    *slot as i64,
                    f.as_ptr() as i64,
                    f.len() as i64,
                    hint as i64,
                    id,
                ]
                .map(|c| self.k(c));
                self.call(
                    "field_set",
                    rt::field_set as *const () as usize,
                    &[a[0], a[1], a[2], a[3], a[4], bits, xt],
                    false,
                    true,
                );
            }
        }
        Some(())
    }

    /// What an eight-byte element of a packed vector holds for `x` (`bits`: its encoding): a vector of `f32`s holds the
    /// walker's carriers.
    fn element(&mut self, x: Val, bits: V) -> V {
        if x.ty == Ty::Flt(FloatTy::F32) {
            self.carrier(x.v, x.r32)
        } else {
            bits
        }
    }

    /// `v[i]` of a packed vector: when the slot's view (`rt::View`, store or read; the helper fills a read one) has this
    /// element type and `i` is in bounds, read the element's bits in place; else the helper (which also fails an index
    /// out of bounds, as the walker does).
    fn view_load(&mut self, slot: usize, i: &Val, ty: Ty, size: i64, helper: impl FnOnce(&mut Self) -> V) -> V {
        let at = rt::VIEW_AT + (slot % rt::VIEWS * std::mem::size_of::<rt::View>()) as i32;
        let flags = cranelift_codegen::ir::MemFlags::trusted();
        let key = self.b.ins().load(types::I64, flags, self.ctx, at);
        let ptr = self.b.ins().load(types::I64, flags, self.ctx, at + 8);
        let len = self.b.ins().load(types::I64, flags, self.ctx, at + 16);
        // a read view's key has `READ_VIEW` set: the same view, readable but not writable
        let key = self.b.ins().band_imm(key, !rt::READ_VIEW);
        let same = self
            .b
            .ins()
            .icmp_imm(IntCC::Equal, key, rt::view_key(slot, ty));
        // unsigned: a negative index is out of bounds
        let inside = self.b.ins().icmp(IntCC::UnsignedLessThan, i.v, len);
        let hit = self.b.ins().band(same, inside);
        let (fast, slow, join) = (
            self.b.create_block(),
            self.b.create_block(),
            self.b.create_block(),
        );
        let r = self.b.append_block_param(join, super::lower::cty(ty));
        self.b.ins().brif(hit, fast, &[], slow, &[]);
        self.b.switch_to_block(fast);
        self.b.seal_block(fast);
        // test-only mutant `viewreadidx` (debug builds): every element read at index 0 (inside the vector)
        let k = if mutant(self.it, "viewreadidx") {
            self.b.ins().iconst(types::I64, 0)
        } else {
            i.v
        };
        let off = self.b.ins().imul_imm(k, size);
        let addr = self.b.ins().iadd(ptr, off);
        let (x, exact) = match ty {
            Ty::Bool => (self.b.ins().load(types::I8, flags, addr, 0), None),
            // the walker's carrier: an f32, or a value no f32 equals (or a signalling NaN), which the helper decides
            Ty::Flt(FloatTy::F32) => {
                let d = self.b.ins().load(types::F64, flags, addr, 0);
                let n = self.b.ins().fdemote(types::F32, d);
                (n, Some(self.exact32(d, n)))
            }
            ty => (
                self.b.ins().load(super::lower::cty(ty), flags, addr, 0),
                None,
            ),
        };
        let n = self
            .b
            .ins()
            .load(types::I64, flags, self.ctx, rt::VIEW_READS);
        let n = self.b.ins().iadd_imm(n, 1);
        self.b.ins().store(flags, n, self.ctx, rt::VIEW_READS);
        match exact {
            Some(ok) => self.b.ins().brif(ok, join, &[x.into()], slow, &[]),
            None => self.b.ins().jump(join, &[x.into()]),
        };
        self.b.switch_to_block(slow);
        self.b.seal_block(slow);
        let y = helper(self);
        let y = self.from_bits(y, ty);
        self.b.ins().jump(join, &[y.into()]);
        self.b.switch_to_block(join);
        self.b.seal_block(join);
        r
    }

    /// `v[i] = x` into a packed vector: when the slot's view (`rt::View`, filled by an earlier `index_set`)
    /// has this element type and `i` is in bounds, write the element's bits in place; else `index_set`.
    fn view_store(&mut self, slot: usize, i: &Val, x: Val, bits: V, size: i64) {
        let at = rt::VIEW_AT + (slot % rt::VIEWS * std::mem::size_of::<rt::View>()) as i32;
        let flags = cranelift_codegen::ir::MemFlags::trusted();
        let key = self.b.ins().load(types::I64, flags, self.ctx, at);
        let ptr = self.b.ins().load(types::I64, flags, self.ctx, at + 8);
        let len = self.b.ins().load(types::I64, flags, self.ctx, at + 16);
        let same = self.b.ins().icmp_imm(IntCC::Equal, key, rt::view_key(slot, x.ty));
        // unsigned: a negative index is out of bounds
        let inside = self.b.ins().icmp(IntCC::UnsignedLessThan, i.v, len);
        let hit = self.b.ins().band(same, inside);
        let (fast, slow, join) = (self.b.create_block(), self.b.create_block(), self.b.create_block());
        self.b.ins().brif(hit, fast, &[], slow, &[]);
        self.b.switch_to_block(fast);
        self.b.seal_block(fast);
        // test-only mutant `viewidx` (debug builds): every element stored at index 0 (inside the vector)
        let k = if mutant(self.it, "viewidx") { self.b.ins().iconst(types::I64, 0) } else { i.v };
        let off = self.b.ins().imul_imm(k, size);
        let addr = self.b.ins().iadd(ptr, off);
        if size == 1 {
            self.b.ins().istore8(flags, bits, addr, 0);
        } else {
            let e = self.element(x, bits);
            self.b.ins().store(flags, e, addr, 0);
        }
        let n = self.b.ins().load(types::I64, flags, self.ctx, rt::VIEW_STORES);
        let n = self.b.ins().iadd_imm(n, 1);
        self.b.ins().store(flags, n, self.ctx, rt::VIEW_STORES);
        self.b.ins().jump(join, &[]);
        self.b.switch_to_block(slow);
        self.b.seal_block(slow);
        let a = [slot as i64, code(i.ty), code(x.ty)].map(|c| self.k(c));
        self.call("index_set", rt::index_set as *const () as usize, &[a[0], i.v, a[1], bits, a[2]], false, true);
        self.b.ins().jump(join, &[]);
        self.b.switch_to_block(join);
        self.b.seal_block(join);
    }

    /// `target = value` / `target op= value` (the walker evaluates the value first).
    pub(super) fn assign(&mut self, target: E, value: E, op: Option<CompoundOp>) -> Option<()> {
        let bop = op.map(compound_to_binary);
        if let (Expression::Identifier { name, .. }, None) = (target, op) {
            if let Some(Bind::Struct(sid)) = self.lookup(name).cloned() {
                return self.assign_struct(sid, value);
            }
        }
        let rhs = self.expr(value)?;
        let field = self.struct_target(target);
        if let (Expression::Identifier { .. }, _) | (_, Some(_)) = (target, field) {
            let id = match (target, field) {
                (_, Some(id)) => id,
                (Expression::Identifier { name, .. }, None) => match self.lookup(name)?.clone() {
                    Bind::Var(id) => id,
                    _ => return None,
                },
                _ => return None,
            };
            let cur = Val::of(self.b.use_var(self.vars[id].var), self.vars[id].ty);
            let new = match bop {
                None => self.retag(cur.ty, rhs)?,
                Some(bop) => self.binary(bop, cur, rhs)?,
            };
            return self.set_var(id, new);
        }
        let t = self.target(target)?;
        let new = match bop {
            None => rhs,
            Some(bop) => {
                let cur = self.load(&t)?;
                self.binary(bop, cur, rhs)?
            }
        };
        self.store(&t, new)
    }
}
