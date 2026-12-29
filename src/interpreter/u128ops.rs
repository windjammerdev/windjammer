//! `u128` arithmetic over the full range.
//!
//! Integers are stored as `i128`; a `u128` above `i128::MAX` keeps its bit pattern (a negative
//! `i128`), so every place that interprets the number goes through these helpers: arithmetic,
//! comparison, formatting, parsing, float conversion and the integer methods.

use super::error::{panic_ctl, R};
use super::int::IntTy;
use super::value::Value;
use crate::parser::BinaryOp;

#[inline]
pub(crate) fn bits(v: i128) -> u128 {
    v as u128
}

#[inline]
fn val(v: u128) -> Value {
    Value::Int(v as i128, IntTy::U128)
}

fn overflow(op: &str) -> super::error::Ctl {
    panic_ctl(format!("attempt to {} with overflow", op))
}

/// `a op b` for two `u128` operands (Rust's checked semantics: overflow panics).
pub(crate) fn binary(op: BinaryOp, a: i128, b: i128) -> R {
    let (x, y) = (bits(a), bits(b));
    Ok(match op {
        BinaryOp::Add => val(x.checked_add(y).ok_or_else(|| overflow("add"))?),
        BinaryOp::Sub => val(x.checked_sub(y).ok_or_else(|| overflow("subtract"))?),
        BinaryOp::Mul => val(x.checked_mul(y).ok_or_else(|| overflow("multiply"))?),
        BinaryOp::Div => {
            if y == 0 {
                return Err(panic_ctl("attempt to divide by zero"));
            }
            val(x / y)
        }
        BinaryOp::Mod => {
            if y == 0 {
                return Err(panic_ctl(
                    "attempt to calculate the remainder with a divisor of zero",
                ));
            }
            val(x % y)
        }
        BinaryOp::BitAnd => val(x & y),
        BinaryOp::BitOr => val(x | y),
        BinaryOp::BitXor => val(x ^ y),
        BinaryOp::Shl | BinaryOp::Shr => {
            if !(0..128).contains(&b) {
                return Err(overflow(if op == BinaryOp::Shl {
                    "shift left"
                } else {
                    "shift right"
                }));
            }
            val(if op == BinaryOp::Shl { x << b } else { x >> b })
        }
        BinaryOp::Eq => Value::Bool(x == y),
        BinaryOp::Ne => Value::Bool(x != y),
        BinaryOp::Lt => Value::Bool(x < y),
        BinaryOp::Le => Value::Bool(x <= y),
        BinaryOp::Gt => Value::Bool(x > y),
        BinaryOp::Ge => Value::Bool(x >= y),
        BinaryOp::And | BinaryOp::Or => {
            return Err(super::error::unsupported("logical operator on integers"))
        }
    })
}

fn arg_bits(args: &[Value], i: usize) -> Option<u128> {
    match args.get(i) {
        Some(Value::Int(n, _)) => Some(bits(*n)),
        Some(Value::Ref(p)) => match p.read().ok()? {
            Value::Int(n, _) => Some(bits(n)),
            _ => None,
        },
        _ => None,
    }
}

/// The integer methods on a `u128` receiver: every method `trait Integer` of `std/rust_core.wji` declares has its answer
/// here, over the full range, because the shared implementations (`builtins/num.rs`) compute in `i128`. The match has no
/// `_` arm: a method added to the declaration does not compile until it is answered for `u128` too.
///
/// `None` (the shared implementation runs) for a name the declaration does not have, and for a missing argument.
pub(crate) fn method(name: &str, a: i128, args: &[Value]) -> Option<R> {
    use crate::stdlib_surface::int_method::IntMethod as M;
    let method = M::declared(name)?;
    let x = bits(a);
    let y = || arg_bits(args, 0);
    let exp = || y().map(|n| n as u32); // declared `u32`: an exponent, a shift or a rotation
    let opt = |r: Option<u128>| Value::option(r.map(val));
    let count = |n: u32| Value::Int(n as i128, IntTy::U32);
    let opt_count = |n: Option<u32>| Value::option(n.map(count));
    let pair = |(r, wrapped): (u128, bool)| Value::tuple(vec![val(r), Value::Bool(wrapped)]);
    let or_panic = |r: Option<u128>, op: &str| r.map(val).ok_or_else(|| overflow(op));
    Some(Ok(match method {
        // a `u128` is never negative
        M::Abs => val(x),
        M::Signum => val(u128::from(x > 0)),
        M::IsPositive => Value::Bool(x > 0),
        M::IsNegative => Value::Bool(false),
        // rustc has them on signed integers only: the shared implementation refuses the call
        M::CheckedAbs | M::CheckedIsqrt => return None,

        M::Pow => return Some(or_panic(x.checked_pow(exp()?), "multiply")),
        M::Min => val(x.min(y()?)),
        M::Max => val(x.max(y()?)),
        M::Clamp => {
            let (lo, hi) = (y()?, arg_bits(args, 1)?);
            if lo > hi {
                return Some(Err(panic_ctl("assertion failed: min <= max")));
            }
            val(x.clamp(lo, hi))
        }
        M::DivEuclid => return Some(binary(BinaryOp::Div, a, y()? as i128)),
        M::RemEuclid => return Some(binary(BinaryOp::Mod, a, y()? as i128)),
        M::AbsDiff => val(x.abs_diff(y()?)),
        M::Isqrt => val(x.isqrt()),
        M::NextPowerOfTwo => return Some(or_panic(x.checked_next_power_of_two(), "add")),
        M::IsPowerOfTwo => Value::Bool(x.is_power_of_two()),
        M::ToString => Value::str(x.to_string()),

        M::RotateLeft => val(x.rotate_left(exp()?)),
        M::RotateRight => val(x.rotate_right(exp()?)),
        M::SwapBytes => val(x.swap_bytes()),
        M::ReverseBits => val(x.reverse_bits()),
        M::CountOnes => count(x.count_ones()),
        M::CountZeros => count(x.count_zeros()),
        M::LeadingZeros => count(x.leading_zeros()),
        M::TrailingZeros => count(x.trailing_zeros()),

        M::CheckedAdd => opt(x.checked_add(y()?)),
        M::CheckedSub => opt(x.checked_sub(y()?)),
        M::CheckedMul => opt(x.checked_mul(y()?)),
        M::CheckedDiv => opt(x.checked_div(y()?)),
        M::CheckedRem => opt(x.checked_rem(y()?)),
        M::CheckedNeg => opt(x.checked_neg()),
        M::CheckedPow => opt(x.checked_pow(exp()?)),
        M::CheckedShl => opt(x.checked_shl(exp()?)),
        M::CheckedShr => opt(x.checked_shr(exp()?)),
        M::CheckedDivEuclid => opt(x.checked_div_euclid(y()?)),
        M::CheckedRemEuclid => opt(x.checked_rem_euclid(y()?)),
        M::CheckedIlog => opt_count(x.checked_ilog(y()?)),
        M::CheckedIlog2 => opt_count(x.checked_ilog2()),
        M::CheckedIlog10 => opt_count(x.checked_ilog10()),
        M::CheckedNextPowerOfTwo => opt(x.checked_next_power_of_two()),
        M::CheckedNextMultipleOf => opt(x.checked_next_multiple_of(y()?)),

        M::WrappingAdd => val(x.wrapping_add(y()?)),
        M::WrappingSub => val(x.wrapping_sub(y()?)),
        M::WrappingMul => val(x.wrapping_mul(y()?)),
        M::WrappingNeg => val(x.wrapping_neg()),
        M::WrappingPow => val(x.wrapping_pow(exp()?)),
        M::WrappingShl => val(x.wrapping_shl(exp()?)),
        M::WrappingShr => val(x.wrapping_shr(exp()?)),
        M::SaturatingAdd => val(x.saturating_add(y()?)),
        M::SaturatingSub => val(x.saturating_sub(y()?)),
        M::SaturatingMul => val(x.saturating_mul(y()?)),
        M::SaturatingPow => val(x.saturating_pow(exp()?)),
        M::OverflowingAdd => pair(x.overflowing_add(y()?)),
        M::OverflowingSub => pair(x.overflowing_sub(y()?)),
        M::OverflowingMul => pair(x.overflowing_mul(y()?)),
    }))
}

/// `u128` text for Display/Debug.
pub(crate) fn display(a: i128) -> String {
    bits(a).to_string()
}
