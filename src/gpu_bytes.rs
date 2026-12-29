//! `@derive(GpuBytes)`: the one definition of which struct fields a GPU byte view may hold and how they are laid out.
//!
//! A struct that lists `GpuBytes` in its `@derive(..)` gets `to_bytes(self) -> Vec<u8>`: its fields in declaration
//! order, each in native byte order, with no padding between them. `bool` is four bytes (a GPU `u32`, 1 or 0), and a
//! fixed-size array `[T; N]` is its elements in order. Any other field type is refused at the derive (WJ0017), and a
//! struct that also writes its own `to_bytes` is refused as a duplicate definition (WJ0021).
//!
//! `wj check` (`check/gpu_bytes.rs`), the interpreter (`interpreter/call.rs`) and the Rust backend
//! (`codegen/rust/item_generation.rs`) all read this module; none of them keeps its own list. Design note:
//! `docs/design/gpu-bytes-derive.md`.

use crate::parser::{Decorator, DecoratorKind, Expression, StructDecl, Type};

/// The name a struct lists in `@derive(..)` to ask for the byte view.
pub const DERIVE_NAME: &str = "GpuBytes";

/// The method the derive gives the struct.
pub const METHOD: &str = "to_bytes";

/// A scalar a GPU byte view may hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuScalar {
    F32,
    F64,
    I8,
    I16,
    I32,
    I64,
    U8,
    U16,
    U32,
    U64,
    /// Four bytes: the `u32` 1 for `true`, 0 for `false`.
    Bool,
}

impl GpuScalar {
    /// The bytes this scalar takes.
    pub fn width(self) -> usize {
        match self {
            GpuScalar::I8 | GpuScalar::U8 => 1,
            GpuScalar::I16 | GpuScalar::U16 => 2,
            GpuScalar::F32 | GpuScalar::I32 | GpuScalar::U32 | GpuScalar::Bool => 4,
            GpuScalar::F64 | GpuScalar::I64 | GpuScalar::U64 => 8,
        }
    }

    fn of(ty: &Type) -> Option<GpuScalar> {
        Some(match ty {
            Type::Float => GpuScalar::F64,
            Type::Int => GpuScalar::I64,
            Type::Int32 => GpuScalar::I32,
            Type::Uint => GpuScalar::U64,
            Type::Bool => GpuScalar::Bool,
            Type::Custom(name) => match name.as_str() {
                "f32" => GpuScalar::F32,
                "f64" => GpuScalar::F64,
                "i8" => GpuScalar::I8,
                "i16" => GpuScalar::I16,
                "i32" => GpuScalar::I32,
                "i64" => GpuScalar::I64,
                "u8" => GpuScalar::U8,
                "u16" => GpuScalar::U16,
                "u32" => GpuScalar::U32,
                "u64" => GpuScalar::U64,
                // `usize`/`isize` change width with the target (4 bytes on wasm32): no fixed GPU layout
                _ => return None,
            },
            _ => return None,
        })
    }
}

/// The layout of one field of a `GpuBytes` struct.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GpuField {
    Scalar(GpuScalar),
    /// `[T; N]`: `N` elements of `T`, in order.
    Array(Box<GpuField>, usize),
}

impl GpuField {
    /// The layout of a field of declared type `ty`, `None` when the derive does not allow the type.
    pub fn of(ty: &Type) -> Option<GpuField> {
        match ty {
            Type::Array(inner, n) => Some(GpuField::Array(Box::new(GpuField::of(inner)?), *n)),
            _ => GpuScalar::of(ty).map(GpuField::Scalar),
        }
    }

    /// The bytes this field takes.
    pub fn size(&self) -> usize {
        match self {
            GpuField::Scalar(s) => s.width(),
            GpuField::Array(inner, n) => inner.size() * n,
        }
    }
}

/// Does this struct list `GpuBytes` in a `@derive(..)`?
pub fn derives(decl: &StructDecl<'_>) -> bool {
    derives_in(&decl.decorators)
}

/// Does this decorator list hold a `@derive(..)` that lists `GpuBytes`?
pub fn derives_in(decorators: &[Decorator<'_>]) -> bool {
    decorators
        .iter()
        .filter(|d| d.is(DecoratorKind::Derive))
        .any(|d| {
            let mut names = Vec::new();
            d.collect_trait_identifiers(&mut names);
            names.iter().any(|n| is_derive_name(n))
        })
}

/// Each `GpuBytes` listed in an `@auto(..)` of this decorator list, as written. The byte view has one spelling,
/// `@derive(GpuBytes)`: `wj check` refuses each of these at the struct (WJ0017, with a fix that moves it to
/// `@derive(GpuBytes)`), and no engine gives the struct `to_bytes` for it.
pub fn listed_in_auto<'ast>(decorators: &[Decorator<'ast>]) -> Vec<&'ast Expression<'ast>> {
    fn walk<'ast>(e: &'ast Expression<'ast>, out: &mut Vec<&'ast Expression<'ast>>) {
        match e {
            Expression::Identifier { name, .. } if is_derive_name(name) => out.push(e),
            Expression::Tuple { elements, .. } => elements.iter().for_each(|&x| walk(x, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for d in decorators.iter().filter(|d| d.is(DecoratorKind::Auto)) {
        for (_key, expr) in &d.arguments {
            walk(*expr, &mut out);
        }
    }
    out
}

/// Is `d` a `@derive(..)` that lists a trait besides `GpuBytes` (or lists nothing, `@derive()`)? `GpuBytes` is no Rust trait: a `@derive(GpuBytes)`
/// alone leaves the struct's derived traits to inference exactly as a struct without `@derive`.
pub fn lists_trait_derives(d: &Decorator<'_>) -> bool {
    if !d.is(DecoratorKind::Derive) {
        return false;
    }
    let mut names = Vec::new();
    d.collect_trait_identifiers(&mut names);
    names.is_empty() || names.iter().any(|n| !is_derive_name(n))
}

/// Is this trait name (as written in `@derive(..)`, maybe path-qualified) the `GpuBytes` derive?
pub fn is_derive_name(name: &str) -> bool {
    name.rsplit("::").next() == Some(DERIVE_NAME)
}

/// Why the derive cannot lay out this struct, `None` when it can: a struct without named fields, or the first
/// field whose type the derive does not allow.
pub fn refusal<'d>(decl: &'d StructDecl<'_>) -> Option<Refusal<'d>> {
    if decl.tuple_fields.is_some() || decl.fields.is_empty() {
        return Some(Refusal::NoNamedFields);
    }
    decl.fields
        .iter()
        .find(|f| GpuField::of(&f.field_type).is_none())
        .map(|f| Refusal::Field {
            name: &f.name,
            ty: &f.field_type,
        })
}

/// What `refusal` found.
#[derive(Debug)]
pub enum Refusal<'d> {
    /// A tuple struct or a struct without fields.
    NoNamedFields,
    /// A field whose type the derive does not allow.
    Field { name: &'d str, ty: &'d Type },
}

/// The layout of every field of `decl`, in declaration order; `None` when the derive refuses the struct.
pub fn layout(decl: &StructDecl<'_>) -> Option<Vec<(&str, GpuField)>> {
    if refusal(decl).is_some() {
        return None;
    }
    decl.fields
        .iter()
        .map(|f| Some((f.name.as_str(), GpuField::of(&f.field_type)?)))
        .collect()
}

/// One scalar value to encode, as an engine holds it.
#[derive(Debug, Clone, Copy)]
pub enum ScalarValue {
    Float(f64),
    /// An `f32`, bit for bit.
    F32(f32),
    Int(i128),
    Bool(bool),
}

/// Append the bytes of `v` as the scalar `s` (native byte order) to `out`.
pub fn encode_scalar(s: GpuScalar, v: ScalarValue, out: &mut Vec<u8>) {
    let int = |v: ScalarValue| match v {
        ScalarValue::Int(i) => i,
        ScalarValue::Float(f) => f as i128,
        ScalarValue::F32(f) => f as i128,
        ScalarValue::Bool(b) => i128::from(b),
    };
    let float = |v: ScalarValue| match v {
        ScalarValue::Float(f) => f,
        ScalarValue::F32(f) => f64::from(f),
        ScalarValue::Int(i) => i as f64,
        ScalarValue::Bool(b) => f64::from(u8::from(b)),
    };
    match s {
        GpuScalar::F32 => {
            let f = match v {
                ScalarValue::F32(f) => f,
                other => float(other) as f32,
            };
            out.extend_from_slice(&f.to_ne_bytes())
        }
        GpuScalar::F64 => out.extend_from_slice(&float(v).to_ne_bytes()),
        GpuScalar::I8 => out.extend_from_slice(&(int(v) as i8).to_ne_bytes()),
        GpuScalar::I16 => out.extend_from_slice(&(int(v) as i16).to_ne_bytes()),
        GpuScalar::I32 => out.extend_from_slice(&(int(v) as i32).to_ne_bytes()),
        GpuScalar::I64 => out.extend_from_slice(&(int(v) as i64).to_ne_bytes()),
        GpuScalar::U8 => out.extend_from_slice(&(int(v) as u8).to_ne_bytes()),
        GpuScalar::U16 => out.extend_from_slice(&(int(v) as u16).to_ne_bytes()),
        GpuScalar::U32 => out.extend_from_slice(&(int(v) as u32).to_ne_bytes()),
        GpuScalar::U64 => out.extend_from_slice(&(int(v) as u64).to_ne_bytes()),
        GpuScalar::Bool => {
            let on = match v {
                ScalarValue::Bool(b) => b,
                other => int(other) != 0,
            };
            out.extend_from_slice(&u32::from(on).to_ne_bytes())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_widths_match_the_rust_types() {
        assert_eq!(
            GpuField::of(&Type::Custom("f32".into())).map(|f| f.size()),
            Some(4)
        );
        assert_eq!(GpuField::of(&Type::Bool).map(|f| f.size()), Some(4));
        assert_eq!(GpuField::of(&Type::Float).map(|f| f.size()), Some(8));
        assert_eq!(
            GpuField::of(&Type::Array(Box::new(Type::Custom("f32".into())), 4)).map(|f| f.size()),
            Some(16)
        );
        assert_eq!(
            GpuField::of(&Type::Custom("u16".into())).map(|f| f.size()),
            Some(2)
        );
        assert!(GpuField::of(&Type::Custom("usize".into())).is_none());
        assert!(GpuField::of(&Type::String).is_none());
        assert!(GpuField::of(&Type::Vec(Box::new(Type::Custom("f32".into())))).is_none());
    }

    #[test]
    fn bool_is_a_four_byte_u32() {
        let mut out = Vec::new();
        encode_scalar(GpuScalar::Bool, ScalarValue::Bool(true), &mut out);
        assert_eq!(out, 1u32.to_ne_bytes());
    }

    #[test]
    fn derive_name_matches_bare_and_qualified() {
        assert!(
            is_derive_name("GpuBytes")
                && is_derive_name("gpu::GpuBytes")
                && !is_derive_name("Bytes")
        );
    }
}
