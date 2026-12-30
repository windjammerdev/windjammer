//! Type conversion from Windjammer types to Rust types

use crate::parser::Type;
use crate::stdlib_surface::std_types::StdType;

/// How the generated file spells the names in a type.
#[derive(Clone, Copy)]
pub struct TypeSpelling<'f> {
    /// A name as the file spells it: a path into another module, a type of std under the name it has in Rust.
    pub name: &'f dyn Fn(&str) -> String,
    /// The type of std that a name means where the type is written; `None` for the program's own.
    pub std_type: &'f dyn Fn(&str) -> Option<StdType>,
}

/// Windjammer text types: owned Rust form is `String`; borrowed parameters use `&str`.
/// After parser normalization, all string types become `Type::String`. The `Custom` fallback
/// handles legacy metadata from pre-normalization builds.
#[inline]
pub fn is_windjammer_text_type(t: &Type) -> bool {
    crate::ir::formal_predicates::is_windjammer_text_type(t)
}

/// In owned container slots (`Vec<string>`, `Option<string>`, `HashMap` values, etc.),
/// the Windjammer `string` type becomes Rust `String`. The `Custom("str")` fallback
/// handles legacy metadata from pre-normalization builds.
fn type_to_rust_mapped_owned_str_slot(type_: &Type, spelling: TypeSpelling<'_>) -> String {
    match type_ {
        Type::Custom(name) if name == "str" => "String".to_string(),
        _ => type_to_rust_mapped(type_, spelling),
    }
}

/// Parse a Windjammer type name from source annotations (closure params, etc.).
pub fn parse_wj_type_name(s: &str) -> Type {
    if let Some((base, args)) = parse_wj_angled_type_args(s.trim()) {
        return Type::Parameterized(base, args);
    }
    match s.trim() {
        "string" | "String" => Type::String,
        "str" => Type::Custom("str".into()),
        "int" | "i64" => Type::Int,
        "i32" => Type::Custom("i32".into()),
        "uint" | "u64" | "usize" => Type::Uint,
        "bool" => Type::Bool,
        "char" => Type::Custom("char".into()),
        "f32" => Type::Custom("f32".into()),
        "f64" | "float" => Type::Float,
        other => Type::Custom(other.to_string()),
    }
}

fn parse_wj_angled_type_args(s: &str) -> Option<(String, Vec<Type>)> {
    let open = s.find('<')?;
    let close = s.rfind('>')?;
    if open >= close {
        return None;
    }
    let base = s[..open].trim().to_string();
    let inner = &s[open + 1..close];
    let args = split_wj_top_level_commas(inner)
        .into_iter()
        .map(|part| parse_wj_type_name(part.trim()))
        .collect();
    Some((base, args))
}

fn split_wj_top_level_commas(s: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0i32;
    let mut start = 0;
    for (i, ch) in s.char_indices() {
        match ch {
            '<' | '(' | '[' => depth += 1,
            '>' | ')' | ']' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                parts.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    if start < s.len() {
        parts.push(&s[start..]);
    }
    parts
}

/// Whether generic args to this container should use [`type_to_rust_mapped_owned_str_slot`] for
/// `str` (e.g. `HashMap<str, str>` → `HashMap<String, String>`).
fn parameterized_base_uses_owned_str_slots(base: &str) -> bool {
    crate::type_classification::is_owned_str_slot_container(base)
}

/// The Rust name of a type of std that has another one there: `Map` is Rust's `std::collections::HashMap`.
pub(crate) fn wrapped_std_type(name: &str, t: Option<StdType>) -> String {
    t.and_then(StdType::wraps).unwrap_or(name).to_string()
}

/// Convert a Windjammer type to its Rust equivalent, where the program declares no type that std has too.
pub fn type_to_rust(type_: &Type) -> String {
    with_stds_names(|spelling| type_to_rust_mapped(type_, spelling))
}

/// Every name that a type of std has means that one.
fn with_stds_names(write: impl FnOnce(TypeSpelling<'_>) -> String) -> String {
    let std_type = &|name: &str| StdType::from_name(name);
    let name = &|name: &str| wrapped_std_type(name, std_type(name));
    write(TypeSpelling { name, std_type })
}

/// A trait named by its full std path is spelled like any other std item; other names are printed as they are.
fn trait_path(name: &str, spelling: TypeSpelling<'_>) -> String {
    if name.starts_with("std::") {
        (spelling.name)(name)
    } else {
        name.to_string()
    }
}

/// Like [`type_to_rust`], with the names of the type spelled by `spelling` before `module.Type` → `module::Type`.
pub fn type_to_rust_mapped(type_: &Type, spelling: TypeSpelling<'_>) -> String {
    match type_ {
        Type::Int => "i64".to_string(),
        Type::Int32 => "i32".to_string(),
        Type::Uint => "u64".to_string(),
        Type::Float => "f64".to_string(),
        Type::Bool => "bool".to_string(),
        Type::String => "String".to_string(),
        Type::Custom(name) => {
            // Special case: "string" as custom type -> String (for type aliases)
            if name == "string" {
                "String".to_string()
            // Bare `str` (params, returns): Rust `&str`. Owned slots use
            // [`type_to_rust_mapped_owned_str_slot`]; `Box<str>` is special-cased.
            } else if name == "str" {
                "&str".to_string()
            } else {
                // Convert Windjammer module.Type syntax to Rust module::Type
                (spelling.name)(name).replace('.', "::")
            }
        }
        Type::Generic(name) => name.clone(), // Type parameter: T -> T
        Type::Associated(base, assoc_name) => {
            // Parser may classify some module paths as associated types (`ffi::GpuVertex` before
            // type_parser disambiguation, or edge cases). Spell it as
            // `Custom` so `qualify_parent_child_external_path` can insert `ffi::api::...`.
            let dotted = format!("{}::{}", base, assoc_name).replace("::", ".");
            (spelling.name)(&dotted).replace('.', "::")
        }
        Type::TraitObject(trait_name) => format!("dyn {}", trait_path(trait_name, spelling)),
        // `dyn Fn(int) -> int` / `impl FnMut(string)`: the parameters follow the function-pointer conventions
        Type::ClosureTrait {
            kind,
            params,
            return_type,
            dynamic,
        } => {
            let as_pointer = Type::FunctionPointer {
                params: params.clone(),
                return_type: return_type.clone(),
            };
            let rendered = type_to_rust_mapped(&as_pointer, spelling);
            let signature = rendered.strip_prefix("fn").unwrap_or(&rendered);
            format!(
                "{} {}{}",
                if *dynamic { "dyn" } else { "impl" },
                kind,
                signature
            )
        }
        Type::ImplTrait(trait_name) => {
            // THE WINDJAMMER WAY: `trait TraitName` in type position.
            // As a bare type (param or return), use static dispatch: `impl Trait`.
            // Context-dependent dynamic dispatch is handled by the surrounding type
            // (Reference, Vec, Box, Option) which check for ImplTrait in their arms.
            format!("impl {}", trait_path(trait_name, spelling))
        }
        Type::Parameterized(base, args) => {
            // ADR-0004 `Task<T>` -> the runtime's task handle
            if base == crate::parser::task_prefix::TASK_TYPE && args.len() == 1 {
                format!(
                    "windjammer_runtime::task::Task<{}>",
                    type_to_rust_mapped(&args[0], spelling)
                )
            // Dynamic dispatch: Box<trait Foo> -> Box<dyn Foo>
            } else if (spelling.std_type)(base) == Some(StdType::Box) && args.len() == 1 {
                if let Type::ImplTrait(trait_name) = &args[0] {
                    format!("Box<dyn {}>", trait_path(trait_name, spelling))
                } else if matches!(&args[0], Type::Custom(name) if name == "str") {
                    "Box<str>".to_string()
                } else {
                    format!("Box<{}>", type_to_rust_mapped(&args[0], spelling))
                }
            } else {
                // Generic type: Vec<T> -> Vec<T>, HashMap<K, V> -> HashMap<K, V>
                let base_rust = (spelling.name)(base).replace('.', "::");
                let map_arg = |a: &Type| -> String {
                    if parameterized_base_uses_owned_str_slots(base) {
                        type_to_rust_mapped_owned_str_slot(a, spelling)
                    } else {
                        type_to_rust_mapped(a, spelling)
                    }
                };
                format!(
                    "{}<{}>",
                    base_rust,
                    args.iter().map(map_arg).collect::<Vec<_>>().join(", ")
                )
            }
        }
        Type::Option(inner) => {
            // Dynamic dispatch: Option<trait Foo> -> Option<Box<dyn Foo>>
            if let Type::ImplTrait(trait_name) = &**inner {
                format!("Option<Box<dyn {}>>", trait_path(trait_name, spelling))
            } else {
                format!(
                    "Option<{}>",
                    type_to_rust_mapped_owned_str_slot(inner, spelling)
                )
            }
        }
        Type::Result(ok, err) => {
            // Special case: Result<T, string> -> Result<T, String>
            // In Windjammer, `string` is the type, but Rust uses `String` for owned strings
            let ok_rust = type_to_rust_mapped_owned_str_slot(ok, spelling);
            let err_rust = type_to_rust_mapped_owned_str_slot(err, spelling);
            format!("Result<{}, {}>", ok_rust, err_rust)
        }
        Type::Vec(inner) => {
            // Dynamic dispatch: Vec<trait Foo> -> Vec<Box<dyn Foo>> (heterogeneous collection)
            if let Type::ImplTrait(trait_name) = &**inner {
                format!("Vec<Box<dyn {}>>", trait_path(trait_name, spelling))
            } else {
                format!(
                    "Vec<{}>",
                    type_to_rust_mapped_owned_str_slot(inner, spelling)
                )
            }
        }
        Type::Array(inner, size) => {
            format!("[{}; {}]", type_to_rust_mapped(inner, spelling), size)
        }
        Type::Reference(inner) => {
            // Special case: &[T] (slice) vs &Vec<T>
            if let Type::Vec(elem) = &**inner {
                format!("&[{}]", type_to_rust_mapped(elem, spelling))
            // Special case: &[T; N] stays as &[T; N]
            } else if let Type::Array(elem, size) = &**inner {
                format!("&[{}; {}]", type_to_rust_mapped(elem, spelling), size)
            // Phase 2: inferred &str (Reference(Custom("str")))
            } else if matches!(&**inner, Type::Custom(s) if s == "str") {
                "&str".to_string()
            // Vec<String>::contains and similar need &String, not &str
            } else if matches!(&**inner, Type::String) {
                "&String".to_string()
            // Windjammer `string` API default: borrowed → &str
            } else if is_windjammer_text_type(inner) {
                "&str".to_string()
            // Special case: &dyn Trait (don't box when already a reference)
            } else if let Type::TraitObject(trait_name) = &**inner {
                format!("&dyn {}", trait_path(trait_name, spelling))
            // Dynamic dispatch: &trait Foo -> &dyn Foo
            } else if let Type::ImplTrait(trait_name) = &**inner {
                format!("&dyn {}", trait_path(trait_name, spelling))
            } else {
                format!("&{}", type_to_rust_mapped(inner, spelling))
            }
        }
        Type::MutableReference(inner) => {
            // Special case: &mut dyn Trait (don't box when already a reference)
            if let Type::TraitObject(trait_name) = &**inner {
                format!("&mut dyn {}", trait_path(trait_name, spelling))
            // Dynamic dispatch: &mut trait Foo -> &mut dyn Foo
            } else if let Type::ImplTrait(trait_name) = &**inner {
                format!("&mut dyn {}", trait_path(trait_name, spelling))
            } else {
                // FIXED: Don't convert &mut Vec<T> to &mut [T] - slices can't push/pop!
                // Always preserve the exact inner type with &mut prefix
                format!("&mut {}", type_to_rust_mapped(inner, spelling))
            }
        }
        Type::RawPointer { mutable, pointee } => {
            // TDD: Raw pointer types for FFI
            // *const T -> *const T, *mut T -> *mut T
            if *mutable {
                format!("*mut {}", type_to_rust_mapped(pointee, spelling))
            } else {
                format!("*const {}", type_to_rust_mapped(pointee, spelling))
            }
        }
        Type::Tuple(types) => {
            let rust_types: Vec<String> = types
                .iter()
                .map(|t| type_to_rust_mapped(t, spelling))
                .collect();
            format!("({})", rust_types.join(", "))
        }
        Type::Infer => "_".to_string(), // Type inference placeholder
        Type::FunctionPointer {
            params,
            return_type,
        } => {
            // WINDJAMMER DESIGN: Function pointers use &str (not &String!)
            // fn(string, i32) → fn(&str, i32) - idiomatic Rust, no Clippy warnings
            // fn(vec: Vec<T>) → fn(&Vec<T>) - borrowed for non-Copy types
            let param_strs: Vec<String> = params
                .iter()
                .map(|ty| {
                    match ty {
                        // WINDJAMMER DESIGN: String → &str for borrowed parameters
                        Type::String => "&str".to_string(),
                        Type::Custom(name) if name == "string" => "&str".to_string(),
                        // Already explicit references - keep as-is
                        Type::Reference(_) | Type::MutableReference(_) => {
                            type_to_rust_mapped(ty, spelling)
                        }
                        // Copy types - pass by value
                        Type::Int | Type::Int32 | Type::Uint | Type::Float | Type::Bool => {
                            type_to_rust_mapped(ty, spelling)
                        }
                        Type::Custom(name)
                            if matches!(
                                name.as_str(),
                                "i32"
                                    | "i64"
                                    | "u32"
                                    | "u64"
                                    | "f32"
                                    | "f64"
                                    | "bool"
                                    | "char"
                                    | "usize"
                                    | "isize"
                            ) =>
                        {
                            type_to_rust_mapped(ty, spelling)
                        }
                        // Everything else - keep as-is (explicit types are respected)
                        _ => type_to_rust_mapped(ty, spelling),
                    }
                })
                .collect();
            if let Some(ret) = return_type {
                format!(
                    "fn({}) -> {}",
                    param_strs.join(", "),
                    type_to_rust_mapped(ret, spelling)
                )
            } else {
                format!("fn({})", param_strs.join(", "))
            }
        }
    }
}

/// Check if a type contains any references (including nested in Option, Result, etc.)
pub fn type_contains_reference(type_: &Type) -> bool {
    match type_ {
        Type::Reference(_) | Type::MutableReference(_) => true,
        // TDD: Raw pointers are NOT references (different lifetime rules)
        Type::RawPointer { .. } => false,
        Type::Option(inner) => type_contains_reference(inner),
        Type::Result(ok, err) => type_contains_reference(ok) || type_contains_reference(err),
        Type::Vec(inner) => type_contains_reference(inner),
        Type::Array(inner, _) => type_contains_reference(inner),
        Type::Tuple(types) => types.iter().any(type_contains_reference),
        Type::Parameterized(_, args) => args.iter().any(type_contains_reference),
        _ => false,
    }
}

/// True when `ty` still mentions an unbound fn type param (`T`, `K`, `T1`, …).
/// Emitting such a type as a Rust let ascription (`let x: Sender<T> = …`) is invalid
/// outside a generic fn — leave inference to rustc instead (P3.342).
pub fn type_contains_unbound_generic_param(type_: &Type) -> bool {
    match type_ {
        Type::Generic(_) | Type::Custom(_)
            if crate::analyzer::Analyzer::is_generic_type_param(type_) =>
        {
            true
        }
        Type::Option(inner) | Type::Vec(inner) | Type::Array(inner, _) => {
            type_contains_unbound_generic_param(inner)
        }
        Type::Result(ok, err) => {
            type_contains_unbound_generic_param(ok) || type_contains_unbound_generic_param(err)
        }
        Type::Tuple(types) | Type::Parameterized(_, types) => {
            types.iter().any(type_contains_unbound_generic_param)
        }
        Type::Reference(inner) | Type::MutableReference(inner) => {
            type_contains_unbound_generic_param(inner)
        }
        _ => false,
    }
}

/// [`type_to_rust`], adding lifetime 'a to all references.
pub fn type_to_rust_with_lifetime(type_: &Type) -> String {
    with_stds_names(|spelling| with_lifetime(type_, spelling))
}

/// Convert a Windjammer type to Rust, adding lifetime 'a to all references.
/// Used when the function signature requires explicit lifetime annotations.
pub fn with_lifetime(type_: &Type, spelling: TypeSpelling<'_>) -> String {
    match type_ {
        Type::Reference(inner) => {
            // Special case: &Vec<T> → &'a [T]
            if let Type::Vec(elem) = &**inner {
                format!("&'a [{}]", with_lifetime(elem, spelling))
            // Special case: &[T; N]
            } else if let Type::Array(elem, size) = &**inner {
                format!("&'a [{}; {}]", with_lifetime(elem, spelling), size)
            // Special case: &String → &'a str
            } else if is_windjammer_text_type(inner) {
                "&'a str".to_string()
            // Dynamic dispatch references
            } else if let Type::TraitObject(trait_name) = &**inner {
                format!("&'a dyn {}", trait_path(trait_name, spelling))
            } else if let Type::ImplTrait(trait_name) = &**inner {
                format!("&'a dyn {}", trait_path(trait_name, spelling))
            } else {
                format!("&'a {}", with_lifetime(inner, spelling))
            }
        }
        Type::MutableReference(inner) => {
            if let Type::TraitObject(trait_name) = &**inner {
                format!("&'a mut dyn {}", trait_path(trait_name, spelling))
            } else if let Type::ImplTrait(trait_name) = &**inner {
                format!("&'a mut dyn {}", trait_path(trait_name, spelling))
            } else {
                format!("&'a mut {}", with_lifetime(inner, spelling))
            }
        }
        // TDD: Raw pointers don't have lifetimes (unsafe, FFI)
        Type::RawPointer { mutable, pointee } => {
            if *mutable {
                format!("*mut {}", type_to_rust_mapped(pointee, spelling))
            } else {
                format!("*const {}", type_to_rust_mapped(pointee, spelling))
            }
        }
        // For container types, recurse to add lifetime to nested references
        Type::Option(inner) => format!("Option<{}>", with_lifetime(inner, spelling)),
        Type::Result(ok, err) => format!(
            "Result<{}, {}>",
            with_lifetime(ok, spelling),
            with_lifetime(err, spelling)
        ),
        Type::Tuple(types) => {
            let rust_types: Vec<String> =
                types.iter().map(|t| with_lifetime(t, spelling)).collect();
            format!("({})", rust_types.join(", "))
        }
        Type::Parameterized(base, args) => {
            let rust_args: Vec<String> = args.iter().map(|t| with_lifetime(t, spelling)).collect();
            format!("{}<{}>", (spelling.name)(base), rust_args.join(", "))
        }
        // Non-reference types: delegate to standard conversion
        _ => type_to_rust_mapped(type_, spelling),
    }
}

/// Whether a function return type is `Vec<&T>` / `Vec<&mut T>` (either AST shape).
pub(crate) fn return_type_is_vec_of_shared_refs(rt: Option<&Type>) -> bool {
    match rt {
        Some(ty) if crate::type_classification::type_is_vec_container(ty) => match ty {
            Type::Vec(inner) => {
                matches!(**inner, Type::Reference(_) | Type::MutableReference(_))
            }
            Type::Parameterized(_, args) if args.len() == 1 => {
                matches!(args[0], Type::Reference(_) | Type::MutableReference(_))
            }
            Type::Reference(inner) | Type::MutableReference(inner) => {
                return_type_is_vec_of_shared_refs(Some(inner))
            }
            _ => false,
        },
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_primitive_types() {
        assert_eq!(type_to_rust(&Type::Int), "i64");
        assert_eq!(type_to_rust(&Type::String), "String");
        assert_eq!(type_to_rust(&Type::Bool), "bool");
    }

    #[test]
    fn test_reference_types() {
        // Phase 2 &str (inferred string-ref optimization)
        assert_eq!(
            type_to_rust(&Type::Reference(Box::new(Type::Custom("str".to_string())))),
            "&str"
        );
        // &String for contains/Vec<String> passthrough (inferred Reference(String))
        assert_eq!(
            type_to_rust(&Type::Reference(Box::new(Type::String))),
            "&String"
        );
        assert_eq!(type_to_rust(&Type::Reference(Box::new(Type::Int))), "&i64");
    }

    #[test]
    fn test_generic_types() {
        assert_eq!(type_to_rust(&Type::Vec(Box::new(Type::Int))), "Vec<i64>");
        assert_eq!(
            type_to_rust(&Type::Option(Box::new(Type::String))),
            "Option<String>"
        );
    }

    // =========================================================================
    // ImplTrait dispatch inference tests
    // =========================================================================

    #[test]
    fn test_impl_trait_bare_generates_static_dispatch() {
        // trait Foo in bare position -> impl Foo (static dispatch)
        assert_eq!(
            type_to_rust(&Type::ImplTrait("Describable".to_string())),
            "impl Describable"
        );
    }

    #[test]
    fn test_impl_trait_in_reference_generates_dyn() {
        // &trait Foo -> &dyn Foo (dynamic dispatch)
        assert_eq!(
            type_to_rust(&Type::Reference(Box::new(Type::ImplTrait(
                "Describable".to_string()
            )))),
            "&dyn Describable"
        );
    }

    #[test]
    fn test_impl_trait_in_mut_reference_generates_dyn() {
        // &mut trait Foo -> &mut dyn Foo
        assert_eq!(
            type_to_rust(&Type::MutableReference(Box::new(Type::ImplTrait(
                "Resettable".to_string()
            )))),
            "&mut dyn Resettable"
        );
    }

    #[test]
    fn test_impl_trait_in_vec_generates_boxed_dyn() {
        // Vec<trait Foo> -> Vec<Box<dyn Foo>>
        assert_eq!(
            type_to_rust(&Type::Vec(Box::new(Type::ImplTrait(
                "Describable".to_string()
            )))),
            "Vec<Box<dyn Describable>>"
        );
    }

    #[test]
    fn test_impl_trait_in_option_generates_boxed_dyn() {
        // Option<trait Foo> -> Option<Box<dyn Foo>>
        assert_eq!(
            type_to_rust(&Type::Option(Box::new(Type::ImplTrait(
                "Handler".to_string()
            )))),
            "Option<Box<dyn Handler>>"
        );
    }

    #[test]
    fn test_impl_trait_in_box_generates_dyn() {
        // Box<trait Foo> -> Box<dyn Foo>
        assert_eq!(
            type_to_rust(&Type::Parameterized(
                "Box".to_string(),
                vec![Type::ImplTrait("System".to_string())]
            )),
            "Box<dyn System>"
        );
    }
}
