//! `std/rust_core.wji` for the passes that type a call's receiver: the resolver asks it what a method of a core type
//! takes and gives, and [`Analyzer::open_type`] reads the rest of a receiver's type off the declarations of other files.

use super::stdlib_method_traits::lookup_callable_signature;
use super::{Analyzer, SignatureRegistry};
use crate::parser::{Program, Type};
use crate::resolve::{CallFacts, CoreFn, CoreTypes, OpenTy};
use crate::type_classification::{pointee, type_to_registry_base};
use crate::typing::core_surface::{self_type, surface_type_name, CoreSurface};

/// `std/rust_core.wji` parsed once per process (kept with the stdlib registry, like the other derived tables): the
/// numeric solver's session copy, the portable backends and the Rust backend read the same parse.
pub fn shared_core_surface() -> &'static CoreSurface {
    struct Core(CoreSurface);
    let stdlib = SignatureRegistry::stdlib().derived();
    &stdlib.get_or_build(|| Core(CoreSurface::parse())).0
}

/// The core types as the resolver asks for them.
pub struct StdCoreTypes;

impl CoreTypes for StdCoreTypes {
    fn method(&self, receiver: &Type, method: &str) -> Option<CoreFn> {
        let sig = shared_core_surface().method_signature(receiver, method, &[])?;
        let mut generics = Vec::new();
        for t in sig.params.iter().chain(&sig.ret) {
            generic_names(t, &mut generics);
        }
        Some(CoreFn {
            generics,
            params: sig.params,
            ret: sig.ret,
        })
    }

    fn result_for_any(&self, method: &str) -> Option<Type> {
        // a result that names the value's own type (`Option<T>`) is left out
        let ret = shared_core_surface().of_any(method)?.ret?;
        let mut generics = Vec::new();
        generic_names(&ret, &mut generics);
        generics.is_empty().then_some(ret)
    }

    fn function(&self, type_name: &str, function: &str) -> Option<CoreFn> {
        let (mut generics, own, params, ret) =
            shared_core_surface().declared_static(type_name, function)?;
        let ret = ret.unwrap_or_else(|| self_type(type_name, &generics));
        generics.extend(own);
        Some(CoreFn {
            generics,
            params,
            ret: Some(ret),
        })
    }

    fn pointee(&self, receiver: &Type) -> Option<Type> {
        pointee(receiver).cloned()
    }
}

/// The type parameters `t` names that its receiver did not fix (`U` of `map`; the resolver's own holes start with `#`).
fn generic_names(t: &Type, out: &mut Vec<String>) {
    match t {
        Type::Generic(n) if !n.starts_with('#') => out.push(n.clone()),
        Type::Reference(t)
        | Type::MutableReference(t)
        | Type::Vec(t)
        | Type::Array(t, _)
        | Type::Option(t) => generic_names(t, out),
        Type::Result(t, e) => [t, e].into_iter().for_each(|t| generic_names(t, out)),
        Type::Tuple(ts) | Type::Parameterized(_, ts) => {
            ts.iter().for_each(|t| generic_names(t, out))
        }
        Type::FunctionPointer {
            params,
            return_type,
        }
        | Type::ClosureTrait {
            params,
            return_type,
            ..
        } => {
            let gives = return_type.iter().map(|t| &**t);
            params
                .iter()
                .chain(gives)
                .for_each(|t| generic_names(t, out));
        }
        _ => {}
    }
}

/// [`crate::resolve::call_facts`] of one file, with std's declarations of the core types.
pub fn call_facts(program: &Program<'_>) -> CallFacts {
    crate::resolve::call_facts(program, &StdCoreTypes)
}

/// What an `Option` or `Result` holds.
fn payload(t: &Type) -> Option<&Type> {
    match t {
        Type::Reference(t) | Type::MutableReference(t) => payload(t),
        Type::Option(t) | Type::Result(t, _) => Some(t),
        _ => None,
    }
}

/// `t` without the pointers around it (`Grid` of `Rc<Box<Grid>>`).
pub(super) fn pointed_at(t: Type) -> Type {
    match pointee(&t) {
        Some(held) => pointed_at(held.clone()),
        None => t,
    }
}

/// The name in a registry key of a receiver of type `t`: a number by the name an `impl` for it is written with.
pub(super) fn receiver_name(t: &Type) -> Option<String> {
    match t {
        Type::Int => Some("int".into()),
        Type::Float => Some("float".into()),
        // by the name std declares its methods under (`List` is a `Vec`)
        Type::Parameterized(..) => surface_type_name(t)
            .map(str::to_string)
            .or_else(|| type_to_registry_base(t)),
        _ => type_to_registry_base(t),
    }
}

/// What indexing or iterating a value of type `t` gives.
fn element(t: &Type) -> Option<Type> {
    let result_of = |method: &str| {
        shared_core_surface()
            .method_signature(t, method, &[])
            .and_then(|sig| sig.ret)
    };
    if let Some(held) = result_of("get").as_ref().and_then(payload) {
        return Some(held.clone());
    }
    // `into_iter`, or `iter` of a type std declares only that for, gives an iterator; else the value is one
    let over = result_of("into_iter").or_else(|| result_of("iter"));
    match over.unwrap_or_else(|| t.clone()) {
        Type::Parameterized(_, mut items) if items.len() == 1 => items.pop(),
        _ => None,
    }
}

impl Analyzer<'_> {
    /// The type at the end of `way`, by what the other files declare: `registry` holds their functions, the analyzer
    /// their structs.
    pub(super) fn open_type(&self, way: &OpenTy, registry: &SignatureRegistry) -> Option<Type> {
        match way {
            OpenTy::Named(name) => Some(Type::Custom(name.clone())),
            OpenTy::Core(t) => Some(t.clone()),
            OpenTy::ResultOf(path) => {
                let leaf_at = |n: usize| {
                    path.rmatch_indices("::")
                        .nth(n)
                        .map_or(path.as_str(), |(i, _)| &path[i + 2..])
                };
                if registry.is_variant(path) {
                    return Some(Type::Custom(leaf_at(1).rsplit_once("::")?.0.to_string()));
                }
                let sig = [path.as_str(), leaf_at(1)]
                    .into_iter()
                    .find_map(|key| registry.signature_declared_at(key));
                let sig =
                    sig.or_else(|| registry.imported_free_function(path).map(|(_, sig)| sig))?;
                let owner = leaf_at(1).rsplit_once("::").map(|(owner, _)| owner);
                returned(sig.return_type.as_ref()?, owner)
            }
            OpenTy::VariantField(variant, field) => registry.variant_field(variant, field).cloned(),
            OpenTy::Field(of, field) => {
                let of = pointed_at(self.open_type(of, registry)?);
                if let Type::Tuple(parts) = &of {
                    return parts.get(field.parse::<usize>().ok()?).cloned();
                }
                let name = type_to_registry_base(&of)?;
                match self.lookup_struct_fields_for_type(&name) {
                    Some(fields) => fields.get(field.as_str()).cloned(),
                    None => registry.dependency_struct_field(&name, field).cloned(),
                }
            }
            OpenTy::Method(of, method) => {
                let of = self.open_type(of, registry)?;
                if let Some(sig) = shared_core_surface().method_signature(&of, method, &[]) {
                    return sig.ret;
                }
                let of = pointed_at(of);
                let owner = type_to_registry_base(&of)?;
                match lookup_callable_signature(method, Some(&owner), registry) {
                    Some(sig) => match sig.return_type.as_ref()? {
                        Type::Custom(this) if this == "Self" => Some(of),
                        ret => Some(ret.clone()),
                    },
                    // the derived `Clone::clone(&self) -> Self`
                    None if method == "clone" => Some(of),
                    None => StdCoreTypes.result_for_any(method),
                }
            }
            OpenTy::Element(of) => element(&pointed_at(self.open_type(of, registry)?)),
            OpenTy::Payload(of) => payload(&self.open_type(of, registry)?).cloned(),
        }
    }
}

/// The declared result `t` of a function of type `owner`, `Self` read as that type.
fn returned(t: &Type, owner: Option<&str>) -> Option<Type> {
    match (t, owner) {
        (Type::Custom(name), Some(owner)) if name == "Self" => {
            Some(Type::Custom(owner.to_string()))
        }
        _ => Some(t.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resolve::ReceiverType;

    /// The type of each `.set(..)` receiver in `body`, for `rows: Vec<Grid>`.
    fn receivers(body: &str) -> Vec<Option<ReceiverType>> {
        let source = format!(
            "struct Grid {{ k: int }}\nimpl Grid {{ fn set(self, k: int) {{}} }}\n\
             fn each(rows: Vec<Grid>, f: fn(Grid)) {{}}\nfn f(rows: Vec<Grid>) {{\n{body}\n}}\n"
        );
        let mut lexer = crate::lexer::Lexer::new(&source);
        let parser = Box::leak(Box::new(crate::parser::Parser::new(
            lexer.tokenize_with_locations(),
        )));
        let program = parser.parse().unwrap();
        let facts = call_facts(&program);
        let grid = Some(ReceiverType::Named("Grid".into()));
        let known = facts.receivers.into_values();
        known.filter(|t| t.is_none() || *t == grid).collect()
    }

    /// A closure's parameter has the type that the function taking the closure declares for it, `for_each` of a list's
    /// iterator as well as the program's own `each`. A closure nobody declares a type for takes a value of unknown type.
    #[test]
    fn a_closure_parameter_has_the_type_its_taker_declares() {
        let grid = || vec![Some(ReceiverType::Named("Grid".into()))];
        assert_eq!(receivers("rows.iter().for_each(|r| r.set(1))"), grid());
        assert_eq!(receivers("each(rows, |r| r.set(1))"), grid());
        assert_eq!(receivers("let g = |r| r.set(1)"), vec![None]);
    }
}
