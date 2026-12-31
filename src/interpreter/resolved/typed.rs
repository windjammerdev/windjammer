//! Statically typed integer code (ADR-0020 step 1): an expression whose integer width is known at
//! compile time compiles to an `ICode` that yields a raw 64-bit word -- no `Value` is built, matched or
//! dropped on the hot path. Every width up to 64 bits qualifies (`small`): `u64` and `usize` are held as an
//! unsigned pattern, the others sign-extended (`IntTy::number_of`, the encoding machine code uses too); `i128`
//! and `u128` stay on the `Value` path. Every edge (overflow, a zero divisor, a shift out of range, operands
//! encoded differently, out-of-range literals) is delegated to the walker's `int_binary` / `coerce`, so results
//! and panic messages are the walker's.
//!
//! A word names one number per width, and the walker's integers may lie outside their width (a value bound to a
//! declared type of another width keeps its number, `coerce`). So an expression is typed `u64`/`usize` only when
//! every value it can yield is one of that width: docs/design/interp-soundness/word-ints.md.

use crate::interpreter::engine::Interpreter;
use crate::interpreter::error::{panic_ctl, semantic, R};
use crate::interpreter::int::IntTy;
use crate::interpreter::ops::int_binary;
use crate::interpreter::value::Value;
use crate::parser::BinaryOp;
use crate::source_map::Location;

pub(crate) type ICode = Box<dyn Fn(&mut Interpreter, usize) -> R<i64>>;
type Loc = Option<&'static Location>;

/// Widths whose values all fit a 64-bit word (and so are carried unboxed).
pub(super) fn small(t: IntTy) -> bool {
    !matches!(t, IntTy::I128 | IntTy::U128)
}

/// A typed integer operand: a typed local slot, a constant, or code.
pub(super) enum I {
    Slot(usize),
    Const(i64),
    Code(ICode),
}

impl I {
    #[inline(always)]
    pub(super) fn get(&self, it: &mut Interpreter, b: usize) -> R<i64> {
        match self {
            I::Slot(s) => Ok(slot_int(it, b + s)),
            I::Const(c) => Ok(*c),
            I::Code(c) => c(it, b),
        }
    }

    /// The operand's word when it is a constant.
    pub(super) fn constant(&self) -> Option<i64> {
        match self {
            I::Const(k) => Some(*k),
            _ => None,
        }
    }

    pub(super) fn into_code(self) -> ICode {
        match self {
            I::Code(c) => c,
            I::Slot(s) => Box::new(move |it, b| Ok(slot_int(it, b + s))),
            I::Const(c) => Box::new(move |_, _| Ok(c)),
        }
    }
}

/// A typed slot always holds a `Value::Int` of its width that fits a word (see `compile.rs`, slot typing).
#[inline(always)]
pub(super) fn slot_int(it: &Interpreter, i: usize) -> i64 {
    match &it.rstack[i] {
        Value::Int(a, _) => *a as i64,
        _ => typed_slot_broken(),
    }
}

#[cold]
#[inline(never)]
fn typed_slot_broken() -> i64 {
    panic!("resolved engine: a typed slot holds a non-integer (slot typing bug)")
}

/// Store into a typed slot. Its old value is an integer (written over field by field: a whole `Value` built on the stack
/// and copied in costs a stalled load), or `Unit` before the first store; neither needs a destructor.
#[inline(always)]
pub(super) fn set_int(it: &mut Interpreter, i: usize, v: i64, t: IntTy) {
    let slot = &mut it.rstack[i];
    if let Value::Int(n, w) = slot {
        *n = t.number_of(v);
        *w = t;
    } else {
        std::mem::forget(std::mem::replace(slot, Value::Int(t.number_of(v), t)));
    }
}

/// A `Value` known (by declaration) to be an integer of width `t`; anything else is a type error
/// the program would not have compiled with.
#[inline(always)]
pub(super) fn unbox(v: Value, t: IntTy) -> R<i64> {
    match v {
        Value::Int(a, vt) if vt == t => t.word(a).ok_or_else(|| mismatch(t, &v)),
        other => Err(mismatch(t, &other)),
    }
}

#[cold]
#[inline(never)]
fn mismatch(t: IntTy, v: &Value) -> crate::interpreter::error::Ctl {
    semantic(format!("mismatched types: expected `{}`, found `{}`", t.name(), v.type_name()))
}

/// Can a word of width `from` be bound to a declared `to` (`retype`)? A literal is range-checked there; any other
/// value keeps its number, so the two widths must encode it alike.
pub(super) fn binds(from: IntTy, to: IntTy) -> bool {
    from == IntTy::Lit || to.same_word(from)
}

/// `v` of width `from` bound to a declared `to` (`coerce`): literals are range-checked, the rest retag (`binds`).
#[inline(always)]
pub(super) fn retype(it: &mut Interpreter, v: i64, from: IntTy, to: IntTy, ty: &crate::parser::Type) -> R<i64> {
    if from == IntTy::Lit && !to.fits(v as i128) {
        return it.coerce(Value::Int(v as i128, from), ty).and_then(|x| unbox(x, to));
    }
    Ok(v)
}

/// Bounds of a width narrower than a word; `None` when it is a whole word (no check needed).
fn bounds(t: IntTy) -> Option<(i64, i64)> {
    if t.unsigned_word() {
        return None;
    }
    let (lo, hi) = (t.min() as i64, t.max() as i64);
    (lo != i64::MIN || hi != i64::MAX).then_some((lo, hi))
}

#[cold]
#[inline(never)]
fn slow(op: BinaryOp, x: i64, xt: IntTy, y: i64, yt: IntTy) -> R<i64> {
    match int_binary(op, xt.number_of(x), xt, yt.number_of(y), yt)? {
        Value::Int(v, t) => unbox(Value::Int(v, t), t),
        other => Err(semantic(format!("integer operator produced {}", other.type_name()))),
    }
}

/// The operand widths an operator sees: a literal constant takes the other side's width when it has that value
/// (`IntTy::unify` gives the result that width anyway), so `i - 1` on a `usize` is an operation on two `usize`s.
/// `lk` / `rk`: the operand's value when it is a constant.
pub(super) fn operand_tys(
    (lt, lk): (IntTy, Option<i64>),
    (rt, rk): (IntTy, Option<i64>),
) -> (IntTy, IntTy) {
    let adopt = |t: IntTy, k: Option<i64>, other: IntTy| match k {
        Some(k) if t == IntTy::Lit && other.unsigned_word() && k >= 0 => other,
        _ => t,
    };
    (adopt(lt, lk, rt), adopt(rt, rk, lt))
}

/// How two operands compute together (after `operand_tys`).
#[derive(Clone, Copy, PartialEq, Debug)]
enum Enc {
    /// Both words are signed numbers.
    Signed,
    /// Both words read as `u64` are their numbers, and the result has a `u64`/`usize` width.
    Unsigned,
    /// Neither: computed on `i128` by the walker's own operator.
    Mixed,
}

fn encoding(lt: IntTy, rt: IntTy) -> Enc {
    if !lt.unsigned_word() && !rt.unsigned_word() {
        Enc::Signed
    } else if lt.unsigned_word() && lt.same_word(rt) {
        Enc::Unsigned
    } else {
        Enc::Mixed
    }
}

/// Result width of `l op r` on typed integers (widths from `operand_tys`), or `None` when the operator is not an
/// integer one or its result may be a number the result width's word does not hold (`-1 | x` keeps its number
/// under the width of `x`: the walker's `int_binary` does not range-check a bit operation).
pub(super) fn result_ty(op: BinaryOp, lt: IntTy, rt: IntTy) -> Option<IntTy> {
    use BinaryOp::*;
    match op {
        Add | Sub | Mul | Div | Mod => Some(IntTy::unify(lt, rt)),
        BitAnd | BitOr | BitXor => (encoding(lt, rt) != Enc::Mixed).then(|| IntTy::unify(lt, rt)),
        Shl | Shr => Some(lt),
        _ => None,
    }
}

/// The width of the counter of `start..end` over typed bounds (`None`: some number of the range is not held by a word
/// of that width).
pub(super) fn range_ty(start: (IntTy, Option<i64>), end: (IntTy, Option<i64>)) -> Option<IntTy> {
    let (st, et) = operand_tys(start, end);
    (encoding(st, et) != Enc::Mixed).then(|| IntTy::unify(st, et))
}

/// An operand shape. Hot operators are monomorphized per shape (`shapes!`) so a slot or a
/// constant operand is read inline instead of through `I::get`'s match.
pub(super) trait Get: 'static {
    fn get(&self, it: &mut Interpreter, b: usize) -> R<i64>;
}
struct SlotOp(usize);
struct ConstOp(i64);
impl Get for SlotOp {
    #[inline(always)]
    fn get(&self, it: &mut Interpreter, b: usize) -> R<i64> {
        Ok(slot_int(it, b + self.0))
    }
}
impl Get for ConstOp {
    #[inline(always)]
    fn get(&self, _: &mut Interpreter, _: usize) -> R<i64> {
        Ok(self.0)
    }
}
impl Get for I {
    #[inline(always)]
    fn get(&self, it: &mut Interpreter, b: usize) -> R<i64> {
        I::get(self, it, b)
    }
}

macro_rules! shapes {
    ($l:expr, $r:expr, |$a:ident, $b:ident| $body:expr) => {
        match ($l, $r) {
            (I::Slot(x), I::Const(y)) => {
                let ($a, $b) = (SlotOp(x), ConstOp(y));
                $body
            }
            (I::Slot(x), I::Slot(y)) => {
                let ($a, $b) = (SlotOp(x), SlotOp(y));
                $body
            }
            (l, I::Const(y)) => {
                let ($a, $b) = (l, ConstOp(y));
                $body
            }
            (l, r) => {
                let ($a, $b) = (l, r);
                $body
            }
        }
    };
}

/// A checked operator: `f` on the fast path, the walker's `int_binary` on any edge.
fn checked<A: Get, B: Get, F: Fn(i64, i64) -> Option<i64> + 'static>(
    a: A,
    b: B,
    f: F,
    range: Option<(i64, i64)>,
    op: BinaryOp,
    (lt, rt): (IntTy, IntTy),
    loc: Loc,
) -> ICode {
    Box::new(move |it, base| {
        let x = a.get(it, base)?;
        let y = b.get(it, base)?;
        it.mark(loc);
        match f(x, y) {
            Some(v) if range.is_none_or(|(lo, hi)| v >= lo && v <= hi) => Ok(v),
            _ => slow(op, x, lt, y, rt),
        }
    })
}

/// `l op r` on typed integers (operands left to right, then the operator at `loc`, as the walker). `Err`: not a typed
/// result (`result_ty`), the operands are given back.
pub(super) fn arith(
    op: BinaryOp,
    l: I,
    lt: IntTy,
    r: I,
    rt: IntTy,
    loc: Loc,
) -> Result<(ICode, IntTy), (I, I)> {
    use BinaryOp::*;
    let shift = matches!(op, Shl | Shr);
    let w @ (lt, rt) = if shift {
        (lt, rt)
    } else {
        operand_tys((lt, l.constant()), (rt, r.constant()))
    };
    let Some(ty) = result_ty(op, lt, rt) else {
        return Err((l, r));
    };
    let range = bounds(ty);
    // a word is a shift count in range when it is below the width's bits, whichever way it is encoded
    let bits = ty.bits() as u64;
    let code: ICode = match (op, encoding(lt, rt)) {
        (Shl, _) => checked(
            l,
            r,
            move |x: i64, y: i64| ((y as u64) < bits).then(|| ty.wrap_word(x << y)),
            None,
            op,
            w,
            loc,
        ),
        (Shr, _) if ty.unsigned_word() => checked(
            l,
            r,
            move |x: i64, y: i64| ((y as u64) < bits).then(|| ((x as u64) >> y) as i64),
            None,
            op,
            w,
            loc,
        ),
        (Shr, _) => checked(
            l,
            r,
            move |x: i64, y: i64| ((y as u64) < bits).then(|| x >> y),
            None,
            op,
            w,
            loc,
        ),
        (Add, Enc::Signed) => shapes!(l, r, |a, b| checked(
            a,
            b,
            i64::checked_add,
            range,
            op,
            w,
            loc
        )),
        (Sub, Enc::Signed) => shapes!(l, r, |a, b| checked(
            a,
            b,
            i64::checked_sub,
            range,
            op,
            w,
            loc
        )),
        (Mul, Enc::Signed) => shapes!(l, r, |a, b| checked(
            a,
            b,
            i64::checked_mul,
            range,
            op,
            w,
            loc
        )),
        (Div, Enc::Signed) => checked(
            l,
            r,
            |x: i64, y: i64| divided(x, y, u32::checked_div, i64::checked_div),
            range,
            op,
            w,
            loc,
        ),
        (Mod, Enc::Signed) => shapes!(l, r, |a, b| checked(
            a,
            b,
            |x: i64, y: i64| divided(x, y, u32::checked_rem, i64::checked_rem),
            range,
            op,
            w,
            loc
        )),
        (Add, Enc::Unsigned) => shapes!(l, r, |a, b| checked(
            a,
            b,
            unsigned(u64::checked_add),
            None,
            op,
            w,
            loc
        )),
        (Sub, Enc::Unsigned) => shapes!(l, r, |a, b| checked(
            a,
            b,
            unsigned(u64::checked_sub),
            None,
            op,
            w,
            loc
        )),
        (Mul, Enc::Unsigned) => shapes!(l, r, |a, b| checked(
            a,
            b,
            unsigned(u64::checked_mul),
            None,
            op,
            w,
            loc
        )),
        (Div, Enc::Unsigned) => checked(
            l,
            r,
            |x: i64, y: i64| divided(x, y, u32::checked_div, unsigned(u64::checked_div)),
            None,
            op,
            w,
            loc,
        ),
        (Mod, Enc::Unsigned) => shapes!(l, r, |a, b| checked(
            a,
            b,
            |x: i64, y: i64| divided(x, y, u32::checked_rem, unsigned(u64::checked_rem)),
            None,
            op,
            w,
            loc
        )),
        (BitAnd, _) => checked(l, r, |x: i64, y: i64| Some(x & y), None, op, w, loc),
        (BitOr, _) => checked(l, r, |x: i64, y: i64| Some(x | y), None, op, w, loc),
        (BitXor, _) => checked(l, r, |x: i64, y: i64| Some(x ^ y), None, op, w, loc),
        _ => Box::new(move |it, base| {
            let x = l.get(it, base)?;
            let y = r.get(it, base)?;
            it.mark(loc);
            unbox(
                super::fast::int_op(op, lt.number_of(x), lt, rt.number_of(y), rt)?,
                ty,
            )
        }),
    };
    Ok((code, ty))
}

/// `slot += k` / `slot -= k` on a typed slot of width `t` (`k` of width `u`): `arith` and the store in one step (the
/// counter of most loops). `None`: the operands are not encoded alike, or the operator is neither.
pub(super) fn step(
    op: BinaryOp,
    slot: usize,
    t: IntTy,
    k: i64,
    u: IntTy,
    loc: Loc,
) -> Option<super::Code> {
    let w @ (lt, rt) = operand_tys((t, None), (u, Some(k)));
    Some(match (op, encoding(lt, rt)) {
        (BinaryOp::Add, Enc::Signed) => stepped(slot, t, k, i64::checked_add, op, w, loc),
        (BinaryOp::Sub, Enc::Signed) => stepped(slot, t, k, i64::checked_sub, op, w, loc),
        (BinaryOp::Add, Enc::Unsigned) => {
            stepped(slot, t, k, unsigned(u64::checked_add), op, w, loc)
        }
        (BinaryOp::Sub, Enc::Unsigned) => {
            stepped(slot, t, k, unsigned(u64::checked_sub), op, w, loc)
        }
        _ => return None,
    })
}

fn stepped<F: Fn(i64, i64) -> Option<i64> + 'static>(
    slot: usize,
    t: IntTy,
    k: i64,
    f: F,
    op: BinaryOp,
    (lt, rt): (IntTy, IntTy),
    loc: Loc,
) -> super::Code {
    let range = bounds(t);
    Box::new(move |it, base| {
        let x = slot_int(it, base + slot);
        it.mark(loc);
        let v = match f(x, k) {
            Some(v) if range.is_none_or(|(lo, hi)| v >= lo && v <= hi) => v,
            _ => slow(op, x, lt, k, rt)?,
        };
        set_int(it, base + slot, v, t);
        Ok(Value::Unit)
    })
}

/// A division or remainder of words: by `small` when both are numbers below 2^32 under either encoding (a 32-bit
/// division takes a fraction of a 64-bit one's time), by `wide` otherwise. `None` on a zero divisor or an overflow.
#[inline(always)]
fn divided(
    x: i64,
    y: i64,
    small: impl Fn(u32, u32) -> Option<u32>,
    wide: impl Fn(i64, i64) -> Option<i64>,
) -> Option<i64> {
    match (u32::try_from(x), u32::try_from(y)) {
        (Ok(x), Ok(y)) => small(x, y).map(i64::from),
        _ => wide(x, y),
    }
}

/// A checked `u64` operation on words.
fn unsigned(
    f: impl Fn(u64, u64) -> Option<u64> + 'static,
) -> impl Fn(i64, i64) -> Option<i64> + 'static {
    move |x, y| f(x as u64, y as u64).map(|v| v as i64)
}

fn cmp<A: Get, B: Get, F: Fn(&i64, &i64) -> bool + 'static>(a: A, b: B, f: F, loc: Loc) -> super::fast::Cond {
    Box::new(move |it, base| {
        let x = a.get(it, base)?;
        let y = b.get(it, base)?;
        it.mark(loc);
        Ok(f(&x, &y))
    })
}

/// `l op r` for a comparison of typed integers (never fails once the operands are evaluated).
pub(super) fn compare(
    op: BinaryOp,
    l: I,
    lt: IntTy,
    r: I,
    rt: IntTy,
    loc: Loc,
) -> Option<super::fast::Cond> {
    use BinaryOp::*;
    let (lt, rt) = operand_tys((lt, l.constant()), (rt, r.constant()));
    if encoding(lt, rt) == Enc::Mixed {
        // the numbers themselves, as the walker compares them
        let holds: fn(std::cmp::Ordering) -> bool = match op {
            Eq => std::cmp::Ordering::is_eq,
            Ne => std::cmp::Ordering::is_ne,
            Lt => std::cmp::Ordering::is_lt,
            Le => std::cmp::Ordering::is_le,
            Gt => std::cmp::Ordering::is_gt,
            Ge => std::cmp::Ordering::is_ge,
            _ => return None,
        };
        return Some(cmp(
            l,
            r,
            move |x, y| holds(lt.number_of(*x).cmp(&rt.number_of(*y))),
            loc,
        ));
    }
    // equal words are equal numbers under either encoding; the order of two unsigned words is their `u64` order
    let u = encoding(lt, rt) == Enc::Unsigned;
    Some(match op {
        Eq => shapes!(l, r, |a, b| cmp(a, b, i64::eq, loc)),
        Ne => shapes!(l, r, |a, b| cmp(a, b, i64::ne, loc)),
        Lt if u => shapes!(l, r, |a, b| cmp(a, b, |x, y| (*x as u64) < *y as u64, loc)),
        Le if u => shapes!(l, r, |a, b| cmp(a, b, |x, y| *x as u64 <= *y as u64, loc)),
        Gt if u => shapes!(l, r, |a, b| cmp(a, b, |x, y| *x as u64 > *y as u64, loc)),
        Ge if u => shapes!(l, r, |a, b| cmp(a, b, |x, y| *x as u64 >= *y as u64, loc)),
        Lt => shapes!(l, r, |a, b| cmp(a, b, i64::lt, loc)),
        Le => shapes!(l, r, |a, b| cmp(a, b, i64::le, loc)),
        Gt => shapes!(l, r, |a, b| cmp(a, b, i64::gt, loc)),
        Ge => shapes!(l, r, |a, b| cmp(a, b, i64::ge, loc)),
        _ => return None,
    })
}

/// `-x` on a typed integer: the walker's `negate` (`fits(-x)` or the overflow panic).
pub(super) fn negate(x: I, t: IntTy, loc: Loc) -> ICode {
    let range = bounds(t);
    Box::new(move |it, b| {
        let v = x.get(it, b)?;
        it.mark(loc);
        // an unsigned number negates only at 0
        let neg = if t.unsigned_word() {
            (v == 0).then_some(0)
        } else {
            v.checked_neg()
        };
        match neg {
            Some(n) if range.is_none_or(|(lo, hi)| n >= lo && n <= hi) => Ok(n),
            _ => Err(panic_ctl("attempt to negate with overflow")),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORDS: [IntTy; 11] = [
        IntTy::I8,
        IntTy::I16,
        IntTy::I32,
        IntTy::I64,
        IntTy::Isize,
        IntTy::U8,
        IntTy::U16,
        IntTy::U32,
        IntTy::U64,
        IntTy::Usize,
        IntTy::Lit,
    ];
    const OPS: [BinaryOp; 10] = [
        BinaryOp::Add,
        BinaryOp::Sub,
        BinaryOp::Mul,
        BinaryOp::Div,
        BinaryOp::Mod,
        BinaryOp::BitAnd,
        BinaryOp::BitOr,
        BinaryOp::BitXor,
        BinaryOp::Shl,
        BinaryOp::Shr,
    ];
    const COMPARISONS: [BinaryOp; 6] = [
        BinaryOp::Eq,
        BinaryOp::Ne,
        BinaryOp::Lt,
        BinaryOp::Le,
        BinaryOp::Gt,
        BinaryOp::Ge,
    ];

    fn numbers(t: IntTy) -> Vec<i128> {
        let mut v = vec![
            t.min(),
            t.min() + 1,
            -2,
            -1,
            0,
            1,
            2,
            3,
            7,
            31,
            63,
            64,
            65,
            100,
            1 << 32,
            (1 << 63) - 1,
            1 << 63,
            (1 << 63) + 1,
            t.max() / 2 + 1,
            t.max() - 1,
            t.max(),
        ];
        // Numbers outside the width as well: the walker keeps a bound value's number (`-1` in a `u32` slot), so every
        // number a word of `t` holds is an operand the typed operators can meet.
        v.retain(|n| t.word(*n).is_some());
        v.sort_unstable();
        v.dedup();
        v
    }

    fn text(r: R) -> String {
        match r {
            Ok(v) => format!("{v:?}"),
            Err(crate::interpreter::error::Ctl::Err(e)) => format!("{:?} {}", e.kind, e.message),
            Err(_) => "control flow".to_string(),
        }
    }

    /// `f` with the operands `(x, lt)`, `(y, rt)` as two slots, and with each in turn as a constant.
    fn shapes_of(
        it: &mut Interpreter,
        (x, lt): (i128, IntTy),
        (y, rt): (i128, IntTy),
        f: &mut dyn FnMut(&mut Interpreter, I, I),
    ) {
        it.rstack = vec![Value::Int(x, lt), Value::Int(y, rt)];
        let (a, b) = (lt.word(x).expect("a word"), rt.word(y).expect("a word"));
        f(it, I::Slot(0), I::Slot(1));
        f(it, I::Slot(0), I::Const(b));
        f(it, I::Const(a), I::Slot(1));
        f(it, I::Const(a), I::Const(b));
        f(
            it,
            I::Code(Box::new(move |_, _| Ok(a))),
            I::Code(Box::new(move |_, _| Ok(b))),
        );
    }

    /// Every operator on every pair of widths at their edges is the walker's `int_binary`: the same number, the same
    /// width, or the same panic. An operator with no typed form gives its operands back.
    #[test]
    fn typed_arithmetic_is_the_walkers() {
        let mut it = Interpreter::new();
        let mut typed_u64 = 0;
        for lt in WORDS {
            for rt in WORDS {
                for x in numbers(lt) {
                    for y in numbers(rt) {
                        for op in OPS {
                            let want = text(int_binary(op, x, lt, y, rt));
                            shapes_of(&mut it, (x, lt), (y, rt), &mut |it, l, r| {
                                if let Ok((code, t)) = arith(op, l, lt, r, rt, None) {
                                    typed_u64 += t.unsigned_word() as usize;
                                    let got =
                                        text(code(it, 0).map(|w| Value::Int(t.number_of(w), t)));
                                    assert_eq!(got, want, "{x} {lt:?} {op:?} {y} {rt:?}");
                                }
                            });
                        }
                    }
                }
            }
        }
        assert!(
            typed_u64 > 10_000,
            "the unsigned operators ran ({typed_u64})"
        );
    }

    /// `slot += k` and `slot -= k` store what the operator yields, or leave the slot as it was and panic as it does.
    #[test]
    fn a_step_is_the_operator_and_the_store() {
        let mut it = Interpreter::new();
        let mut stepped = 0;
        for t in WORDS {
            for x in numbers(t) {
                for (y, u) in numbers(t).into_iter().map(|y| (y, t)).chain([
                    (1, IntTy::Lit),
                    (-1, IntTy::Lit),
                    (300, IntTy::Lit),
                ]) {
                    for op in [BinaryOp::Add, BinaryOp::Sub] {
                        let Some(code) = step(op, 0, t, u.word(y).expect("a word"), u, None) else {
                            continue;
                        };
                        stepped += t.unsigned_word() as usize;
                        it.rstack = vec![Value::Int(x, t)];
                        let want = text(int_binary(op, x, t, y, u));
                        let r = code(&mut it, 0);
                        let slot = format!("{:?}", it.rstack[0]);
                        match r {
                            Ok(_) => assert_eq!(slot, want, "{x} {t:?} {op:?}= {y} {u:?}"),
                            r => assert_eq!(
                                (text(r), slot),
                                (want, format!("{:?}", Value::Int(x, t))),
                                "{x} {t:?} {op:?}= {y} {u:?}"
                            ),
                        }
                    }
                }
            }
        }
        assert!(stepped > 500, "unsigned steps ran ({stepped})");
    }

    #[test]
    fn typed_comparisons_are_the_walkers() {
        let mut it = Interpreter::new();
        for lt in WORDS {
            for rt in WORDS {
                for x in numbers(lt) {
                    for y in numbers(rt) {
                        for op in COMPARISONS {
                            let want = text(int_binary(op, x, lt, y, rt));
                            shapes_of(&mut it, (x, lt), (y, rt), &mut |it, l, r| {
                                let c = compare(op, l, lt, r, rt, None).expect("a comparison");
                                assert_eq!(
                                    text(c(it, 0).map(Value::Bool)),
                                    want,
                                    "{x} {lt:?} {op:?} {y} {rt:?}"
                                );
                            });
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn typed_negation_is_the_walkers() {
        let mut it = Interpreter::new();
        for t in WORDS {
            for x in numbers(t) {
                let w = t.word(x).expect("a word");
                let want = text(it.negate(Value::Int(x, t)));
                let got = text(
                    negate(I::Const(w), t, None)(&mut it, 0).map(|w| Value::Int(t.number_of(w), t)),
                );
                assert_eq!(got, want, "-{x} {t:?}");
            }
        }
    }

    /// `a..b` counts in a typed slot only when every number between the bounds is a word of the counter's width.
    #[test]
    fn a_range_is_typed_when_its_width_holds_every_number() {
        use IntTy::{Lit, Usize, I32, U32};
        let computed = |t| (t, None);
        let constant = |k| (Lit, Some(k));
        assert_eq!(range_ty(constant(0), computed(Usize)), Some(Usize));
        assert_eq!(range_ty(computed(Usize), computed(Usize)), Some(Usize));
        // a `u32` bound may hold a negative number, which a `usize` counter would read as a huge one
        assert_eq!(range_ty(computed(Usize), computed(U32)), None);
        assert_eq!(range_ty(computed(I32), computed(I32)), Some(I32));
        assert_eq!(range_ty(constant(-1), computed(Usize)), None);
        assert_eq!(range_ty(computed(Lit), computed(Usize)), None);
        assert_eq!(range_ty(computed(I32), computed(Usize)), None);
        // the counter takes the first width, and a `u32` does not hold every `usize`
        assert_eq!(range_ty(computed(U32), computed(Usize)), None);
    }

    /// `u64` and `usize` arithmetic, indices and counters have typed forms (they were left to the `Value` path).
    #[test]
    fn the_unsigned_widths_are_typed() {
        for t in [IntTy::U64, IntTy::Usize] {
            assert!(small(t));
            for op in OPS {
                assert_eq!(result_ty(op, t, t), Some(t), "{op:?}");
                let (a, b) = operand_tys((t, None), (IntTy::Lit, Some(1)));
                assert_eq!(result_ty(op, a, b), Some(t), "{op:?} with a literal");
            }
        }
        // a number a word cannot hold under the result's width has none
        assert_eq!(result_ty(BinaryOp::BitOr, IntTy::Usize, IntTy::Lit), None);
        assert_eq!(result_ty(BinaryOp::BitOr, IntTy::I64, IntTy::U64), None);
    }
}
