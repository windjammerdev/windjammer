//! WGSL type mapping and alignment calculation
//!
//! WGSL has strict alignment rules that differ from Rust:
//! - vec2: 8-byte alignment
//! - vec3: 16-byte alignment (!)
//! - vec4: 16-byte alignment
//! - mat4x4: 16-byte alignment
//!
//! The compiler must automatically insert padding to match GPU requirements.

use crate::parser::{Item, Program, Type};
// The backend reads the shading language's words through this file, its one door to `wjsl`.
use crate::wjsl::wgsl_printer::type_to_wgsl;
pub(super) use crate::wjsl::{Lexer, Token};
use crate::wjsl::{ScalarType as WjslScalar, Type as WjslType};
use anyhow::{anyhow, bail, Result};
use std::collections::HashSet;

/// WGSL type representation
#[derive(Debug, Clone, PartialEq)]
pub enum WgslType {
    // Scalar types
    U32,
    I32,
    F32,
    Bool,

    // Vector types
    Vec2F32,
    Vec3F32,
    Vec4F32,
    Vec2U32,
    Vec3U32,
    Vec4U32,
    Vec2I32,
    Vec3I32,
    Vec4I32,

    // Matrix types
    Mat2x2F32,
    Mat3x3F32,
    Mat4x4F32,

    // Complex types
    Array(Box<WgslType>, Option<usize>), // element type, optional size
    Struct(String),                      // struct name

    // Texture types
    Texture2D(Box<WgslType>), // element type (f32, u32, i32)
    Texture3D(Box<WgslType>),
    TextureCube(Box<WgslType>),
    Sampler,
}

impl WgslType {
    /// Convert type for uniform buffer (u32 → f32)
    ///
    /// CRITICAL: WebGPU uniform buffers prefer f32 over u32.
    /// This prevents the black screen bug where host sends f32,
    /// but shader expects u32, causing garbage values!
    pub fn to_uniform_safe_type(&self) -> WgslType {
        match self {
            // Convert u32 → f32 in uniforms
            WgslType::U32 => WgslType::F32,
            WgslType::Vec2U32 => WgslType::Vec2F32,
            WgslType::Vec3U32 => WgslType::Vec3F32,
            WgslType::Vec4U32 => WgslType::Vec4F32,

            // i32 is OK in uniforms (but rare)
            // f32 types are already correct
            // Everything else stays the same
            _ => self.clone(),
        }
    }

    /// Convert to the shared WJSL type model (the single WGSL printer's input).
    pub fn to_wjsl_type(&self) -> WjslType {
        use WjslScalar::{Bool, F32, I32, U32};
        match self {
            WgslType::U32 => WjslType::Scalar(U32),
            WgslType::I32 => WjslType::Scalar(I32),
            WgslType::F32 => WjslType::Scalar(F32),
            WgslType::Bool => WjslType::Scalar(Bool),
            WgslType::Vec2F32 => WjslType::Vec2(Some(F32)),
            WgslType::Vec3F32 => WjslType::Vec3(Some(F32)),
            WgslType::Vec4F32 => WjslType::Vec4(Some(F32)),
            WgslType::Vec2U32 => WjslType::Vec2(Some(U32)),
            WgslType::Vec3U32 => WjslType::Vec3(Some(U32)),
            WgslType::Vec4U32 => WjslType::Vec4(Some(U32)),
            WgslType::Vec2I32 => WjslType::Vec2(Some(I32)),
            WgslType::Vec3I32 => WjslType::Vec3(Some(I32)),
            WgslType::Vec4I32 => WjslType::Vec4(Some(I32)),
            WgslType::Mat2x2F32 => WjslType::Mat2x2(Some(F32)),
            WgslType::Mat3x3F32 => WjslType::Mat3x3(Some(F32)),
            WgslType::Mat4x4F32 => WjslType::Mat4x4(Some(F32)),
            WgslType::Array(elem, size) => {
                WjslType::Array(Box::new(elem.to_wjsl_type()), size.map(|n| n as u32))
            }
            WgslType::Struct(name) => WjslType::Struct(name.clone()),
            WgslType::Texture2D(e) => WjslType::Texture2D(e.texel_scalar()),
            WgslType::Texture3D(e) => WjslType::Texture3D(e.texel_scalar()),
            WgslType::TextureCube(e) => WjslType::TextureCube(e.texel_scalar()),
            WgslType::Sampler => WjslType::Sampler,
        }
    }

    /// Scalar element type of a texture's texel (defaults to f32).
    fn texel_scalar(&self) -> WjslScalar {
        match self.to_wjsl_type() {
            WjslType::Scalar(s) => s,
            _ => WjslScalar::F32,
        }
    }

    /// Get the WGSL type string (printed by the shared WJSL printer)
    pub fn to_wgsl_string(&self) -> String {
        type_to_wgsl(&self.to_wjsl_type())
    }

    /// Get the size in bytes
    pub fn size_bytes(&self) -> usize {
        match self {
            WgslType::U32 | WgslType::I32 | WgslType::F32 => 4,
            WgslType::Bool => 4, // WGSL bools are 4 bytes

            WgslType::Vec2F32 | WgslType::Vec2U32 | WgslType::Vec2I32 => 8,
            WgslType::Vec3F32 | WgslType::Vec3U32 | WgslType::Vec3I32 => 12,
            WgslType::Vec4F32 | WgslType::Vec4U32 | WgslType::Vec4I32 => 16,

            WgslType::Mat2x2F32 => 16,
            WgslType::Mat3x3F32 => 48,
            WgslType::Mat4x4F32 => 64,

            WgslType::Array(elem_type, Some(size)) => elem_type.size_bytes() * size,
            WgslType::Array(_, None) => 0, // Runtime-sized arrays
            WgslType::Struct(_) => 0,      // Need struct registry to compute

            WgslType::Texture2D(_)
            | WgslType::Texture3D(_)
            | WgslType::TextureCube(_)
            | WgslType::Sampler => {
                0 // Textures/samplers are opaque handles
            }
        }
    }

    /// Get the alignment in bytes
    /// CRITICAL: WGSL has different alignment rules than Rust!
    pub fn alignment_bytes(&self) -> usize {
        match self {
            WgslType::U32 | WgslType::I32 | WgslType::F32 | WgslType::Bool => 4,

            WgslType::Vec2F32 | WgslType::Vec2U32 | WgslType::Vec2I32 => 8,

            // CRITICAL: vec3 has 16-byte alignment in WGSL!
            WgslType::Vec3F32 | WgslType::Vec3U32 | WgslType::Vec3I32 => 16,

            WgslType::Vec4F32 | WgslType::Vec4U32 | WgslType::Vec4I32 => 16,

            WgslType::Mat2x2F32 => 8,
            WgslType::Mat3x3F32 => 16,
            WgslType::Mat4x4F32 => 16,

            WgslType::Array(elem_type, _) => elem_type.alignment_bytes(),
            WgslType::Struct(_) => 16, // Struct alignment is 16 bytes (largest alignment)

            WgslType::Texture2D(_)
            | WgslType::Texture3D(_)
            | WgslType::TextureCube(_)
            | WgslType::Sampler => {
                1 // Textures/samplers don't have alignment requirements (opaque handles)
            }
        }
    }
}

/// The type names a program declares itself: `struct sampler { .. }` is the program's struct wherever it is used.
#[derive(Debug, Default)]
pub struct ProgramTypes(HashSet<String>);

impl ProgramTypes {
    pub fn of(program: &Program) -> Self {
        ProgramTypes(
            program
                .items
                .iter()
                .filter_map(|item| match item {
                    Item::Struct { decl, .. } => Some(decl.name.clone()),
                    Item::Enum { decl, .. } => Some(decl.name.clone()),
                    _ => None,
                })
                .collect(),
        )
    }

    /// What `name` means in a type: a word of the shading language (`wjsl` reads it, as in a shader), or a name of the program.
    fn meaning(&self, name: &str) -> Token {
        if self.0.contains(name) {
            Token::Ident(name.to_string())
        } else {
            Lexer::word(name)
        }
    }

    /// The name a type of the program is emitted under: its own, with a `_` when the shading language has the word already (some
    /// implementations refuse to declare it again). `sampler_` moves on too, so two names never become one.
    pub fn spelling(&self, name: &str) -> String {
        let is_word = !matches!(Lexer::word(name.trim_end_matches('_')), Token::Ident(_));
        if is_word && self.0.contains(name) {
            format!("{name}_")
        } else {
            name.to_string()
        }
    }
}

/// Map Windjammer type to WGSL type. `declared` holds the program's own type names.
pub fn map_type_to_wgsl(wj_type: &Type, declared: &ProgramTypes) -> Result<WgslType> {
    match wj_type {
        Type::Uint => Ok(WgslType::U32),
        Type::Int => Ok(WgslType::I32), // int -> i32
        Type::Int32 => Ok(WgslType::I32),
        Type::Float => Ok(WgslType::F32),
        Type::Bool => Ok(WgslType::Bool),

        Type::Parameterized(name, args) => {
            // `vec3<T>` and `mat4x4<T>` by the scalar `T`; the others take any element type
            let of_scalar = |by_scalar: fn(WgslType) -> Option<WgslType>| match args
                .first()
                .map(|a| map_type_to_wgsl(a, declared))
            {
                Some(Ok(scalar)) => by_scalar(scalar)
                    .ok_or_else(|| anyhow!("Unsupported {name} element type: {args:?}")),
                _ => bail!("Unsupported {name} element type: {args:?}"),
            };
            let element = || {
                let first = args
                    .first()
                    .ok_or_else(|| anyhow!("{name} requires element type"))?;
                map_type_to_wgsl(first, declared).map(Box::new)
            };
            match declared.meaning(name) {
                Token::Vec2 => of_scalar(|s| match s {
                    WgslType::F32 => Some(WgslType::Vec2F32),
                    WgslType::U32 => Some(WgslType::Vec2U32),
                    WgslType::I32 => Some(WgslType::Vec2I32),
                    _ => None,
                }),
                Token::Vec3 => of_scalar(|s| match s {
                    WgslType::F32 => Some(WgslType::Vec3F32),
                    WgslType::U32 => Some(WgslType::Vec3U32),
                    WgslType::I32 => Some(WgslType::Vec3I32),
                    _ => None,
                }),
                Token::Vec4 => of_scalar(|s| match s {
                    WgslType::F32 => Some(WgslType::Vec4F32),
                    WgslType::U32 => Some(WgslType::Vec4U32),
                    WgslType::I32 => Some(WgslType::Vec4I32),
                    _ => None,
                }),
                Token::Mat4x4 => of_scalar(|s| (s == WgslType::F32).then_some(WgslType::Mat4x4F32)),
                // Unbounded array: array<T>
                Token::Array => Ok(WgslType::Array(element()?, None)),
                Token::Texture2d => Ok(WgslType::Texture2D(element()?)),
                Token::Texture3dType => Ok(WgslType::Texture3D(element()?)),
                Token::TextureCubeType => Ok(WgslType::TextureCube(element()?)),
                _ => bail!("Type {} not supported in WGSL backend", name),
            }
        }

        Type::Array(elem_type, size) => {
            let wgsl_elem_type = map_type_to_wgsl(elem_type, declared)?;
            Ok(WgslType::Array(Box::new(wgsl_elem_type), Some(*size)))
        }

        Type::Custom(name) => Ok(match declared.meaning(name) {
            Token::Sampler => WgslType::Sampler,
            Token::F32 => WgslType::F32,
            Token::U32 => WgslType::U32,
            Token::I32 => WgslType::I32,
            _ => WgslType::Struct(declared.spelling(name)),
        }),

        _ => bail!("Type {:?} not supported in WGSL backend", wj_type),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_wgsl_type_strings() {
        assert_eq!(WgslType::U32.to_wgsl_string(), "u32");
        assert_eq!(WgslType::Vec3F32.to_wgsl_string(), "vec3<f32>");
        assert_eq!(WgslType::Mat4x4F32.to_wgsl_string(), "mat4x4<f32>");
    }

    #[test]
    fn test_wgsl_type_sizes() {
        assert_eq!(WgslType::U32.size_bytes(), 4);
        assert_eq!(WgslType::Vec2F32.size_bytes(), 8);
        assert_eq!(WgslType::Vec3F32.size_bytes(), 12);
        assert_eq!(WgslType::Vec4F32.size_bytes(), 16);
        assert_eq!(WgslType::Mat4x4F32.size_bytes(), 64);
    }

    #[test]
    fn test_wgsl_alignment() {
        assert_eq!(WgslType::U32.alignment_bytes(), 4);
        assert_eq!(WgslType::Vec2F32.alignment_bytes(), 8);

        // CRITICAL: vec3 has 16-byte alignment!
        assert_eq!(WgslType::Vec3F32.alignment_bytes(), 16);

        assert_eq!(WgslType::Vec4F32.alignment_bytes(), 16);
        assert_eq!(WgslType::Mat4x4F32.alignment_bytes(), 16);
    }
}
