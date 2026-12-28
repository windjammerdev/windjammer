//! The typed kernel AST: the device subset of a file, with a type on every node the front end can
//! type from declarations. Built by `front`, printed by `dump`. No lowering lives here (KIR v2 is
//! the only device IR).

use crate::parser::Type;
use std::fmt;

/// A device scalar. `int`/`int32`/`uint`/`float` are the 64/32-bit spellings of the same widths.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scalar {
    Bool,
    I32,
    U32,
    I64,
    U64,
    F16,
    F32,
    F64,
}

impl Scalar {
    /// The scalar a declared type names, if it is one.
    pub fn of(t: &Type) -> Option<Scalar> {
        match t {
            Type::Bool => Some(Scalar::Bool),
            Type::Int => Some(Scalar::I64),
            Type::Int32 => Some(Scalar::I32),
            Type::Uint => Some(Scalar::U64),
            Type::Float => Some(Scalar::F64),
            Type::Custom(name) => Scalar::named(name),
            _ => None,
        }
    }

    /// The scalar a type name or literal suffix spells (`u32`, `f32`, ...).
    pub fn named(name: &str) -> Option<Scalar> {
        Some(match name {
            "bool" => Scalar::Bool,
            "i32" => Scalar::I32,
            "u32" => Scalar::U32,
            "i64" => Scalar::I64,
            "u64" => Scalar::U64,
            "f16" => Scalar::F16,
            "f32" => Scalar::F32,
            "f64" => Scalar::F64,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Scalar::Bool => "bool",
            Scalar::I32 => "i32",
            Scalar::U32 => "u32",
            Scalar::I64 => "i64",
            Scalar::U64 => "u64",
            Scalar::F16 => "f16",
            Scalar::F32 => "f32",
            Scalar::F64 => "f64",
        }
    }
}

/// A device type: scalars, fixed arrays, structs and payload-free enums of those, and device
/// buffers declared by the kernel prelude.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KType {
    Scalar(Scalar),
    Array(Box<KType>, usize),
    Struct(String),
    Enum(String),
    /// A prelude device memory type (`Buffer<T>`): the prelude's name and the element type.
    Device(String, Box<KType>),
}

impl fmt::Display for KType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            KType::Scalar(s) => write!(f, "{}", s.name()),
            KType::Array(t, n) => write!(f, "[{t}; {n}]"),
            KType::Struct(n) | KType::Enum(n) => write!(f, "{n}"),
            KType::Device(n, t) => write!(f, "{n}<{t}>"),
        }
    }
}

/// How a device function was declared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnitKind {
    /// `@kernel`: an entry point.
    Kernel,
    /// `@tile`: an entry point over tiles (tile operations are slice 2).
    Tile,
    /// A plain function a kernel calls: checked and typed as device code.
    Device,
}

/// Whether a parameter is written, from the ownership analysis' `mutated` facts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Read,
    Written,
    /// The analysis did not produce facts for this function.
    Unknown,
}

#[derive(Debug, Clone, PartialEq)]
pub struct KParam {
    pub name: String,
    pub ty: Option<KType>,
    pub access: Access,
}

/// One kernel, tile or device function.
#[derive(Debug, Clone, PartialEq)]
pub struct KUnit {
    pub name: String,
    pub kind: UnitKind,
    pub params: Vec<KParam>,
    pub ret: Option<KType>,
    pub body: Vec<KStmt>,
}

/// What a call reaches, decided by declaration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Callee {
    /// Declared by the kernel prelude.
    Builtin,
    /// A device function of this file.
    Device,
}

#[derive(Debug, Clone, PartialEq)]
pub enum KPat {
    Wildcard,
    Literal(String),
    Variant(String, String),
    Or(Vec<KPat>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum KStmt {
    Let {
        name: String,
        mutable: bool,
        ty: Option<KType>,
        value: KExpr,
    },
    Assign {
        target: KExpr,
        op: Option<String>,
        value: KExpr,
    },
    If {
        cond: KExpr,
        then: Vec<KStmt>,
        els: Option<Vec<KStmt>>,
    },
    /// Counted loop: `for var in start..end` (or `..=`).
    For {
        var: String,
        start: KExpr,
        end: KExpr,
        inclusive: bool,
        body: Vec<KStmt>,
    },
    Match {
        value: KExpr,
        arms: Vec<(KPat, Vec<KStmt>)>,
    },
    Expr(KExpr),
    Return(Option<KExpr>),
    Break,
    Continue,
}

/// An expression and its type (`None`: not decided by declarations, e.g. an unsuffixed literal
/// whose width the width facts decide later).
#[derive(Debug, Clone, PartialEq)]
pub struct KExpr {
    pub kind: KExprKind,
    pub ty: Option<KType>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum KExprKind {
    Lit(String),
    Var(String),
    /// A module-level `const` of a scalar or fixed-array type, read by name.
    Const(String),
    Binary(String, Box<KExpr>, Box<KExpr>),
    Unary(String, Box<KExpr>),
    Index(Box<KExpr>, Box<KExpr>),
    Field(Box<KExpr>, String),
    Call(Callee, String, Vec<KExpr>),
    Cast(Box<KExpr>),
    Variant(String, String),
    StructLit(String, Vec<(String, KExpr)>),
    ArrayLit(Vec<KExpr>),
    Block(Vec<KStmt>),
    /// A construct outside the device subset (already reported).
    Rejected,
}

impl KExpr {
    pub fn new(kind: KExprKind, ty: Option<KType>) -> KExpr {
        KExpr { kind, ty }
    }
    pub fn rejected() -> KExpr {
        KExpr {
            kind: KExprKind::Rejected,
            ty: None,
        }
    }
}
