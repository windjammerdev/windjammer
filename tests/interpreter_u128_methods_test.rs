//! Every integer method `std/rust_core.wji` declares, on a `u128` over its full range, in both interpreter engines and
//! compiled. The interpreter stores a `u128` above `i128::MAX` as a negative `i128`; a method that computed on the stored
//! number gave a wrong answer without a message (`big.checked_ilog2()` was `None`) or never finished (`big.isqrt()`).

use std::process::Command;
use windjammer::stdlib_surface::int_method::IntMethod;

const HALF: u128 = 1 << 127;
const RECEIVERS: [u128; 9] = [0, 1, 2, 7, 1 << 64, HALF - 1, HALF, HALF + 5, u128::MAX];

fn run(flags: &[&str], src: &str) -> (Option<i32>, String, String) {
    let dir = tempfile::TempDir::new().unwrap();
    let file = dir.path().join("main.wj");
    std::fs::write(&file, src).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_wj"))
        .arg("run")
        .args(flags)
        .arg(&file)
        .current_dir(dir.path())
        .output()
        .unwrap();
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (out.status.code(), text(&out.stdout), text(&out.stderr))
}

/// The arguments the program passes to `method`, and what rustc's own method answers; `None` when the call panics or
/// `u128` has no such method. No `_` arm: a method added to the declaration needs its row here.
fn rustc_answers(method: IntMethod, x: u128) -> Vec<(String, String)> {
    use IntMethod as M;
    let one = |s: String| vec![(String::new(), s)];
    let with = |ys: &[u128], f: &dyn Fn(u128) -> Option<String>| -> Vec<(String, String)> {
        ys.iter()
            .filter_map(|&y| Some((y.to_string(), f(y)?)))
            .collect()
    };
    let ys = [0, 1, 3, HALF, u128::MAX];
    let nonzero = &ys[1..];
    let exps = [0, 1, 2, 5, 127, 200];
    let shifts = [0, 1, 64, 127, 128, 131];
    let dbg = |v: Option<u128>| Some(format!("{v:?}"));
    let pair = |v: (u128, bool)| Some(format!("{v:?}"));
    let text = |v: u128| Some(v.to_string());
    match method {
        // on signed integers only
        M::Abs | M::Signum | M::IsPositive | M::IsNegative | M::CheckedAbs | M::CheckedIsqrt => {
            vec![]
        }
        M::Pow => with(&exps, &|y| x.checked_pow(y as u32).map(|v| v.to_string())),
        M::Min => with(&ys, &|y| text(x.min(y))),
        M::Max => with(&ys, &|y| text(x.max(y))),
        M::Clamp => [(2, 7), (7, HALF + 1), (HALF, u128::MAX)]
            .iter()
            .map(|&(lo, hi)| (format!("{lo}, {hi}"), x.clamp(lo, hi).to_string()))
            .collect(),
        M::DivEuclid => with(nonzero, &|y| text(x.div_euclid(y))),
        M::RemEuclid => with(nonzero, &|y| text(x.rem_euclid(y))),
        M::AbsDiff => with(&ys, &|y| text(x.abs_diff(y))),
        M::Isqrt => one(x.isqrt().to_string()),
        M::NextPowerOfTwo => x
            .checked_next_power_of_two()
            .map(|v| (String::new(), v.to_string()))
            .into_iter()
            .collect(),
        M::IsPowerOfTwo => one(x.is_power_of_two().to_string()),
        M::ToString => one(x.to_string()),
        M::RotateLeft => with(&shifts, &|y| text(x.rotate_left(y as u32))),
        M::RotateRight => with(&shifts, &|y| text(x.rotate_right(y as u32))),
        M::SwapBytes => one(x.swap_bytes().to_string()),
        M::ReverseBits => one(x.reverse_bits().to_string()),
        M::CountOnes => one(x.count_ones().to_string()),
        M::CountZeros => one(x.count_zeros().to_string()),
        M::LeadingZeros => one(x.leading_zeros().to_string()),
        M::TrailingZeros => one(x.trailing_zeros().to_string()),
        M::CheckedAdd => with(&ys, &|y| dbg(x.checked_add(y))),
        M::CheckedSub => with(&ys, &|y| dbg(x.checked_sub(y))),
        M::CheckedMul => with(&ys, &|y| dbg(x.checked_mul(y))),
        M::CheckedDiv => with(&ys, &|y| dbg(x.checked_div(y))),
        M::CheckedRem => with(&ys, &|y| dbg(x.checked_rem(y))),
        M::CheckedNeg => one(format!("{:?}", x.checked_neg())),
        M::CheckedPow => with(&exps, &|y| dbg(x.checked_pow(y as u32))),
        M::CheckedShl => with(&shifts, &|y| dbg(x.checked_shl(y as u32))),
        M::CheckedShr => with(&shifts, &|y| dbg(x.checked_shr(y as u32))),
        M::CheckedDivEuclid => with(&ys, &|y| dbg(x.checked_div_euclid(y))),
        M::CheckedRemEuclid => with(&ys, &|y| dbg(x.checked_rem_euclid(y))),
        M::CheckedIlog => with(&ys, &|y| Some(format!("{:?}", x.checked_ilog(y)))),
        M::CheckedIlog2 => one(format!("{:?}", x.checked_ilog2())),
        M::CheckedIlog10 => one(format!("{:?}", x.checked_ilog10())),
        M::CheckedNextPowerOfTwo => one(format!("{:?}", x.checked_next_power_of_two())),
        M::CheckedNextMultipleOf => with(&ys, &|y| dbg(x.checked_next_multiple_of(y))),
        M::WrappingAdd => with(&ys, &|y| text(x.wrapping_add(y))),
        M::WrappingSub => with(&ys, &|y| text(x.wrapping_sub(y))),
        M::WrappingMul => with(&ys, &|y| text(x.wrapping_mul(y))),
        M::WrappingNeg => one(x.wrapping_neg().to_string()),
        M::WrappingPow => with(&exps, &|y| text(x.wrapping_pow(y as u32))),
        M::WrappingShl => with(&shifts, &|y| text(x.wrapping_shl(y as u32))),
        M::WrappingShr => with(&shifts, &|y| text(x.wrapping_shr(y as u32))),
        M::SaturatingAdd => with(&ys, &|y| text(x.saturating_add(y))),
        M::SaturatingSub => with(&ys, &|y| text(x.saturating_sub(y))),
        M::SaturatingMul => with(&ys, &|y| text(x.saturating_mul(y))),
        M::SaturatingPow => with(&exps, &|y| text(x.saturating_pow(y as u32))),
        M::OverflowingAdd => with(&ys, &|y| pair(x.overflowing_add(y))),
        M::OverflowingSub => with(&ys, &|y| pair(x.overflowing_sub(y))),
        M::OverflowingMul => with(&ys, &|y| pair(x.overflowing_mul(y))),
    }
}

/// The program that prints every call on every receiver, and each call with rustc's answer.
fn program() -> (String, Vec<(String, String)>) {
    let (mut calls, mut body) = (Vec::new(), String::new());
    for x in RECEIVERS {
        body.push_str(&format!("    let x{x}: u128 = {x}\n"));
        for method in IntMethod::ALL {
            for (args, answer) in rustc_answers(*method, x) {
                let call = format!("x{x}.{}({args})", method.name());
                body.push_str(&format!("    println(\"${{{call}:?}}\")\n"));
                // `{:?}` quotes a string
                calls.push((
                    call,
                    if *method == IntMethod::ToString {
                        format!("{answer:?}")
                    } else {
                        answer
                    },
                ));
            }
        }
    }
    (format!("fn main() {{\n{body}}}\n"), calls)
}

fn assert_answers(flags: &[&str]) {
    let (src, calls) = program();
    assert!(
        calls.len() > 1000,
        "every declared method on every receiver: {}",
        calls.len()
    );
    let (code, out, err) = run(flags, &src);
    assert_eq!(code, Some(0), "{flags:?}: {err}");
    assert_eq!(out.lines().count(), calls.len());
    let wrong: Vec<String> = calls
        .iter()
        .zip(out.lines())
        .filter(|((_, want), got)| want != got)
        .map(|((call, want), got)| format!("{call}: {got}, rustc says {want}"))
        .collect();
    assert!(
        wrong.is_empty(),
        "{flags:?}: {} of {} calls are wrong:\n{}",
        wrong.len(),
        calls.len(),
        wrong.join("\n")
    );
}

#[test]
fn every_declared_method_answers_as_rustc_does_interpreted() {
    assert_answers(&["--interpret"]);
    assert_answers(&["--interpret", "--no-jit"]);
    assert_answers(&["--interpret", "--engine", "walker"]);
}

#[test]
fn every_declared_method_answers_as_rustc_does_compiled() {
    assert_answers(&["--compiled"]);
}

#[test]
fn a_u128_result_that_does_not_fit_stops_the_program_in_both_engines() {
    let big = u128::MAX;
    for (call, message) in [
        (format!("({big}, 2)"), "x.pow(y as u32)", "with overflow"),
        (
            format!("({big}, 0)"),
            "x.next_power_of_two() + y",
            "attempt to add with overflow",
        ),
        (
            format!("({big}, 0)"),
            "x.div_euclid(y)",
            "attempt to divide by zero",
        ),
        (
            format!("({big}, 0)"),
            "x.rem_euclid(y)",
            "attempt to calculate the remainder with a divisor of zero",
        ),
        (format!("({big}, 0)"), "x.clamp(x, y)", "min"),
    ]
    .map(|(xy, expr, message)| {
        (
            format!("    let (x, y): (u128, u128) = {xy}\n    println(\"${{{expr}}}\")\n"),
            message,
        )
    }) {
        for mode in ["--interpret", "--compiled"] {
            let (code, out, err) = run(&[mode], &format!("fn main() {{\n{call}}}\n"));
            assert_eq!(
                (code, out.as_str()),
                (Some(101), ""),
                "{mode} {call}: {err}"
            );
            assert!(err.contains(message), "{mode} {call}: {err}");
        }
    }
}

/// `overflowing_sub` and `next_power_of_two` are declared for every width.
#[test]
fn the_newly_declared_methods_work_on_the_other_widths() {
    let src = r#"fn main() {
    let a: u8 = 3
    let b: i8 = -128
    let c: i64 = -9223372036854775807
    let d: u64 = 5000000000
    println("${a.overflowing_sub(5):?} ${b.overflowing_sub(1):?} ${c.overflowing_sub(7):?} ${a.overflowing_sub(1):?}")
    println("${a.next_power_of_two()} ${d.next_power_of_two()}")
}
"#;
    for mode in ["--interpret", "--compiled"] {
        let (code, out, err) = run(&[mode], src);
        assert_eq!(
            (code, out.as_str()),
            (
                Some(0),
                "(254, true) (127, true) (9223372036854775802, true) (2, false)\n4 8589934592\n"
            ),
            "{mode}: {err}"
        );
        let (code, out, err) = run(
            &[mode],
            "fn main() {\n    let x: u8 = 200\n    println(\"${x.next_power_of_two()}\")\n}\n",
        );
        assert_eq!(
            (code, out.as_str()),
            (Some(101), ""),
            "{mode}: 256 is no `u8`: {err}"
        );
        assert!(
            err.contains("attempt to add with overflow"),
            "{mode}: {err}"
        );
    }
}

/// The shared `isqrt` looped forever on a negative number and on `i128::MAX`.
#[test]
fn isqrt_ends_for_every_number() {
    let src = r#"fn main() {
    let most: i128 = 170141183460469231731687303715884105727
    let square: i64 = 9223372030926249001
    println("${most.isqrt()} ${square.isqrt()} ${(square - 1).isqrt()}")
    let below: i32 = -5
    println("${below.isqrt()}")
}
"#;
    for mode in ["--interpret", "--compiled"] {
        let (code, out, err) = run(&[mode], src);
        assert_eq!(
            (code, out.as_str()),
            (Some(101), "13043817825332782212 3037000499 3037000498\n"),
            "{mode}: {err}"
        );
        assert!(
            err.contains("argument of integer square root cannot be negative"),
            "{mode}: {err}"
        );
    }
}
