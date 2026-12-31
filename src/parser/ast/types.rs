// AST Types - Windjammer Abstract Syntax Tree Definitions
//
// This module contains all AST (Abstract Syntax Tree) type definitions for Windjammer.
// These types represent the parsed structure of Windjammer source code.

use crate::source_map::Location;

// ============================================================================
// SOURCE LOCATION
// ============================================================================

/// Optional source location for error reporting
/// None means location information is not available
pub type SourceLocation = Option<Location>;

// ============================================================================
// TYPE SYSTEM
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Type {
    Int,
    Int32,
    Uint,
    Float,
    Bool,
    String,
    Custom(String),
    Generic(String),                  // Type parameter: T, U, V
    Parameterized(String, Vec<Type>), // Generic type: Vec<T>, HashMap<K, V>
    Associated(String, String),       // Associated type: Self::Item, T::Output (base, assoc_name)
    TraitObject(String),              // Trait object: dyn Trait
    ImplTrait(String),                // trait Describable -> compiler decides impl vs dyn
    Option(Box<Type>),
    Result(Box<Type>, Box<Type>),
    Vec(Box<Type>),          // Dynamic array: Vec<T>
    Array(Box<Type>, usize), // Fixed-size array: [T; N]
    Reference(Box<Type>),
    MutableReference(Box<Type>),
    RawPointer {
        mutable: bool,
        pointee: Box<Type>,
    }, // Raw pointer: *const T, *mut T (for FFI)
    Tuple(Vec<Type>), // Tuple type: (T1, T2, T3)
    Infer,            // Type inference placeholder: _
    FunctionPointer {
        params: Vec<Type>,
        return_type: Option<Box<Type>>,
    }, // Function pointer: fn(int, string) -> bool
    /// A closure trait with its signature: `dyn Fn(int) -> int` (`dynamic`), `impl FnMut(string)`. `kind` is
    /// `Fn`, `FnMut` or `FnOnce`.
    ClosureTrait {
        kind: String,
        params: Vec<Type>,
        return_type: Option<Box<Type>>,
        dynamic: bool,
    },
}

// Type parameter with optional trait bounds
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TypeParam {
    pub name: String,
    pub bounds: Vec<String>, // Trait bounds: ["Display", "Clone", "Send"]
}

// Associated type declaration in traits or implementation
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AssociatedType {
    pub name: String,                // e.g., "Item", "Output"
    pub concrete_type: Option<Type>, // None in trait declaration, Some(Type) in impl
}

/// The builtin container families that codegen branches on. The parser spells `Vec<T>` as `Type::Vec`;
/// types built outside the parser (signature tables, generated metadata) may still spell the same
/// family `Type::Parameterized("Vec", ..)`. This one view decides the family from the type, so
/// consumers match the variant and never compare a spelling themselves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuiltinContainer {
    Vec,
    HashMap,
    BTreeMap,
}

impl BuiltinContainer {
    /// Family of a type spelled as a name (`Map` is the Windjammer spelling of `HashMap`).
    fn from_spelling(name: &str) -> Option<Self> {
        match name {
            "Vec" => Some(Self::Vec),
            "HashMap" | "Map" => Some(Self::HashMap),
            "BTreeMap" => Some(Self::BTreeMap),
            _ => None,
        }
    }
}

impl Type {
    /// This type with every name in it (a type, a trait, the path before an associated type) replaced by `rename`'s.
    pub fn map_names(&self, rename: &mut dyn FnMut(&str) -> String) -> Type {
        let all = |types: &[Type], rename: &mut dyn FnMut(&str) -> String| {
            types
                .iter()
                .map(|t| t.map_names(rename))
                .collect::<Vec<_>>()
        };
        match self {
            Type::Int
            | Type::Int32
            | Type::Uint
            | Type::Float
            | Type::Bool
            | Type::String
            | Type::Infer
            | Type::Generic(_) => self.clone(),
            Type::Option(t) => Type::Option(Box::new(t.map_names(rename))),
            Type::Result(t, e) => {
                Type::Result(Box::new(t.map_names(rename)), Box::new(e.map_names(rename)))
            }
            Type::Vec(t) => Type::Vec(Box::new(t.map_names(rename))),
            Type::Array(t, n) => Type::Array(Box::new(t.map_names(rename)), *n),
            Type::Reference(t) => Type::Reference(Box::new(t.map_names(rename))),
            Type::MutableReference(t) => Type::MutableReference(Box::new(t.map_names(rename))),
            Type::RawPointer { mutable, pointee } => Type::RawPointer {
                mutable: *mutable,
                pointee: Box::new(pointee.map_names(rename)),
            },
            Type::Custom(name) => Type::Custom(rename(name)),
            Type::Parameterized(name, args) => Type::Parameterized(rename(name), all(args, rename)),
            Type::Associated(base, name) => Type::Associated(rename(base), name.clone()),
            Type::TraitObject(name) => Type::TraitObject(rename(name)),
            Type::ImplTrait(name) => Type::ImplTrait(rename(name)),
            Type::Tuple(ts) => Type::Tuple(all(ts, rename)),
            Type::FunctionPointer {
                params,
                return_type,
            } => Type::FunctionPointer {
                params: all(params, rename),
                return_type: return_type.as_ref().map(|t| Box::new(t.map_names(rename))),
            },
            Type::ClosureTrait {
                kind,
                params,
                return_type,
                dynamic,
            } => Type::ClosureTrait {
                kind: kind.clone(),
                params: all(params, rename),
                return_type: return_type.as_ref().map(|t| Box::new(t.map_names(rename))),
                dynamic: *dynamic,
            },
        }
    }

    /// Family of a `Vec` / map type, whether spelled as the dedicated variant or `Parameterized`.
    pub fn builtin_container(&self) -> Option<BuiltinContainer> {
        match self {
            Type::Vec(_) => Some(BuiltinContainer::Vec),
            Type::Parameterized(name, _) => BuiltinContainer::from_spelling(name),
            _ => None,
        }
    }

    /// Family of a `Custom` type name that carries its generic arguments in the text (`Vec<T>`).
    pub fn builtin_container_of_custom_text(name: &str) -> Option<BuiltinContainer> {
        BuiltinContainer::from_spelling(name.split('<').next().unwrap_or(""))
    }

    pub fn is_vec_type(&self) -> bool {
        self.builtin_container() == Some(BuiltinContainer::Vec)
    }

    /// The element type of a `Vec<T>`, in either spelling (a `Parameterized` Vec needs exactly one argument).
    pub fn vec_element_type(&self) -> Option<&Type> {
        match self {
            Type::Vec(inner) => Some(inner.as_ref()),
            Type::Parameterized(_, args) if self.is_vec_type() && args.len() == 1 => args.first(),
            _ => None,
        }
    }

    /// The first type argument of a `Parameterized` `Option` / `Result` (the spelling of those
    /// wrappers that the dedicated `Type::Option` / `Type::Result` variants do not cover).
    pub fn parameterized_wrapper_payload(&self) -> Option<&Type> {
        match self {
            Type::Parameterized(name, args) if matches!(name.as_str(), "Option" | "Result") => args.first(),
            _ => None,
        }
    }
}
