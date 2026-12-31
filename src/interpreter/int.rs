//! Integer width model: every integer value carries its Rust width so overflow,
//! wrapping and casts behave like the compiled program (panic on overflow).

use crate::parser::Type;

/// Rust integer widths. `Lit` is an unsuffixed literal whose width is not yet known;
/// it adopts the width of the other operand / the declared type it is bound to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IntTy {
    I8,
    I16,
    I32,
    I64,
    I128,
    Isize,
    U8,
    U16,
    U32,
    U64,
    U128,
    Usize,
    Lit,
}

impl IntTy {
    pub fn from_name(name: &str) -> Option<IntTy> {
        Some(match name {
            "i8" => IntTy::I8,
            "i16" => IntTy::I16,
            "i32" => IntTy::I32,
            "i64" | "int" => IntTy::I64,
            "i128" => IntTy::I128,
            "isize" => IntTy::Isize,
            "u8" => IntTy::U8,
            "u16" => IntTy::U16,
            "u32" => IntTy::U32,
            "u64" | "uint" => IntTy::U64,
            "u128" => IntTy::U128,
            "usize" => IntTy::Usize,
            _ => return None,
        })
    }

    pub fn from_type(t: &Type) -> Option<IntTy> {
        match t {
            Type::Int => Some(IntTy::I64),
            Type::Int32 => Some(IntTy::I32),
            Type::Uint => Some(IntTy::U64),
            Type::Custom(n) => IntTy::from_name(n),
            Type::Reference(inner) | Type::MutableReference(inner) => IntTy::from_type(inner),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            IntTy::I8 => "i8",
            IntTy::I16 => "i16",
            IntTy::I32 => "i32",
            IntTy::I64 | IntTy::Lit => "i64",
            IntTy::I128 => "i128",
            IntTy::Isize => "isize",
            IntTy::U8 => "u8",
            IntTy::U16 => "u16",
            IntTy::U32 => "u32",
            IntTy::U64 => "u64",
            IntTy::U128 => "u128",
            IntTy::Usize => "usize",
        }
    }

    pub fn bits(self) -> u32 {
        match self {
            IntTy::I8 | IntTy::U8 => 8,
            IntTy::I16 | IntTy::U16 => 16,
            IntTy::I32 | IntTy::U32 => 32,
            IntTy::I64 | IntTy::U64 | IntTy::Isize | IntTy::Usize | IntTy::Lit => 64,
            IntTy::I128 | IntTy::U128 => 128,
        }
    }

    pub fn signed(self) -> bool {
        matches!(
            self,
            IntTy::I8 | IntTy::I16 | IntTy::I32 | IntTy::I64 | IntTy::I128 | IntTy::Isize | IntTy::Lit
        )
    }

    pub fn min(self) -> i128 {
        if self.signed() {
            if self.bits() == 128 {
                i128::MIN
            } else {
                -(1i128 << (self.bits() - 1))
            }
        } else {
            0
        }
    }

    pub fn max(self) -> i128 {
        if self.signed() {
            if self.bits() == 128 {
                i128::MAX
            } else {
                (1i128 << (self.bits() - 1)) - 1
            }
        } else if self.bits() >= 127 {
            i128::MAX // the largest literal; larger u128 values are bit patterns (`u128ops.rs`)
        } else {
            (1i128 << self.bits()) - 1
        }
    }

    #[inline(always)]
    pub fn fits(self, v: i128) -> bool {
        // (min, max) per variant, in declaration order (hot: every checked operation)
        const RANGE: [(i128, i128); 13] = [
            (i8::MIN as i128, i8::MAX as i128),
            (i16::MIN as i128, i16::MAX as i128),
            (i32::MIN as i128, i32::MAX as i128),
            (i64::MIN as i128, i64::MAX as i128),
            (i128::MIN, i128::MAX),
            (i64::MIN as i128, i64::MAX as i128),
            (0, u8::MAX as i128),
            (0, u16::MAX as i128),
            (0, u32::MAX as i128),
            (0, u64::MAX as i128),
            (0, i128::MAX),
            (0, u64::MAX as i128),
            (i64::MIN as i128, i64::MAX as i128),
        ];
        let (lo, hi) = RANGE[self as usize];
        v >= lo && v <= hi
    }

    /// Wrap `v` into this width (two's complement), as `as` and `wrapping_*` do.
    pub fn wrap(self, v: i128) -> i128 {
        let bits = self.bits();
        if bits >= 128 {
            return v;
        }
        let modulus = 1i128 << bits;
        let mut r = v.rem_euclid(modulus);
        if self.signed() && r >= (modulus >> 1) {
            r -= modulus;
        }
        r
    }

    /// `u64` / `usize`: a 64-bit word holds their values as an unsigned pattern. Every other width up to 64 bits (and an
    /// open literal) is held sign-extended. `i128` / `u128` do not fit a word.
    #[inline(always)]
    pub(crate) fn unsigned_word(self) -> bool {
        matches!(self, IntTy::U64 | IntTy::Usize)
    }

    /// The value the word `w` holds at this width.
    #[inline(always)]
    pub(crate) fn number_of(self, w: i64) -> i128 {
        if self.unsigned_word() {
            w as u64 as i128
        } else {
            w as i128
        }
    }

    /// The word holding `v` at this width (`None`: no word reads back as `v`).
    #[inline(always)]
    pub(crate) fn word(self, v: i128) -> Option<i64> {
        let w = v as i64;
        (self.number_of(w) == v).then_some(w)
    }

    /// `wrap` on words: the value of `w` (at any width) cast to this width, as a word. A word is its value modulo 2^64,
    /// so its low bits decide the result whichever width it had.
    #[inline(always)]
    pub(crate) fn wrap_word(self, w: i64) -> i64 {
        match self {
            IntTy::I8 => w as i8 as i64,
            IntTy::I16 => w as i16 as i64,
            IntTy::I32 => w as i32 as i64,
            IntTy::U8 => w as u8 as i64,
            IntTy::U16 => w as u16 as i64,
            IntTy::U32 => w as u32 as i64,
            _ => w,
        }
    }

    /// Does every word of width `from` hold the same number when it is read at this width? Only when both widths
    /// encode alike: a `u8`/`u16`/`u32` slot can hold a negative number (a value bound to a declared type keeps its
    /// number in the walker), which a `u64`/`usize` reading of the word would turn into a large positive one.
    pub(crate) fn same_word(self, from: IntTy) -> bool {
        from.unsigned_word() == self.unsigned_word()
    }

    /// Result width of a binary operation: a literal adopts the other side.
    pub fn unify(a: IntTy, b: IntTy) -> IntTy {
        if a == IntTy::Lit {
            b
        } else {
            a
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_and_wrapping() {
        assert_eq!(IntTy::U8.max(), 255);
        assert_eq!(IntTy::I8.min(), -128);
        assert_eq!(IntTy::I32.wrap(2147483648), -2147483648);
        assert_eq!(IntTy::U8.wrap(-1), 255);
        assert_eq!(IntTy::U64.wrap(-1), 18446744073709551615);
        assert!(!IntTy::I32.fits(2147483648));
    }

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

    /// Every value of a word-sized width survives the trip through its word, and nothing else does.
    #[test]
    fn a_word_holds_exactly_its_widths_values() {
        for t in WORDS {
            for v in [t.min(), t.min() + 1, 0, 1, t.max() - 1, t.max()] {
                assert_eq!(t.word(v).map(|w| t.number_of(w)), Some(v), "{t:?} {v}");
            }
        }
        for t in [IntTy::U64, IntTy::Usize] {
            assert_eq!(t.word(-1), None);
            assert_eq!(t.word(t.max() + 1), None);
        }
        assert_eq!(IntTy::I64.word(1 << 63), None);
    }

    #[test]
    fn wrapping_a_word_is_wrapping_its_value() {
        for from in WORDS {
            for w in [
                0,
                1,
                -1,
                127,
                128,
                255,
                256,
                -129,
                40000,
                70000,
                1 << 31,
                (1 << 32) - 1,
                1 << 32,
                i64::MIN,
                i64::MAX,
                i64::MIN + 1,
            ] {
                for to in WORDS {
                    assert_eq!(
                        to.number_of(to.wrap_word(w)),
                        to.wrap(from.number_of(w)),
                        "{w} as {from:?} as {to:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn same_word_means_the_same_number() {
        for from in WORDS {
            for to in WORDS {
                // Out-of-range numbers too: the walker keeps a bound value's number whatever its declared width.
                let same = [
                    from.min(),
                    -1,
                    0,
                    1,
                    from.max(),
                    i64::MIN as i128,
                    i64::MAX as i128,
                    u64::MAX as i128,
                ]
                .into_iter()
                .filter(|v| from.word(*v).is_some())
                .all(|v| {
                    let w = from.word(v).expect("a value of the width");
                    to.number_of(w) == v
                });
                assert_eq!(to.same_word(from), same, "{from:?} read as {to:?}");
            }
        }
    }
}
