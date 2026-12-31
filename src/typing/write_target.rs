//! What a member access that writes reaches through a type, by declaration (Rust's `DerefMut` step).

use super::core_surface::CoreSurface;
use crate::parser::Type;

impl CoreSurface {
    /// The type a method or field of `ty` is looked up on when `ty` itself declares none of that name: the target of a
    /// reference, and the type argument a std type hands out from its declared `deref_mut(&mut self) -> &mut T`.
    /// `None` for every other type, one the surface does not declare included. Ask the type's own declarations first: a
    /// program's type that shares a std type's name answers there.
    pub fn write_target<'t>(&self, ty: &'t Type) -> Option<&'t Type> {
        match ty {
            Type::Reference(inner) | Type::MutableReference(inner) => Some(inner),
            Type::Parameterized(name, args) => {
                let (generics, _, _, ret) = self.declared(
                    crate::type_classification::type_name_leaf(name),
                    "deref_mut",
                )?;
                let Some(Type::MutableReference(target)) = ret else {
                    return None;
                };
                let (Type::Generic(target) | Type::Custom(target)) = *target else {
                    return None;
                };
                args.get(generics.iter().position(|g| *g == target)?)
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(name: &str) -> Type {
        Type::Parameterized(name.to_string(), vec![Type::Custom("Lamp".to_string())])
    }

    #[test]
    fn the_declared_deref_mut_decides() {
        let surface = CoreSurface::parse();
        let lamp = Type::Custom("Lamp".to_string());
        assert_eq!(surface.write_target(&of("Box")), Some(&lamp));
        assert_eq!(surface.write_target(&of("std::boxed::Box")), Some(&lamp));
        assert_eq!(
            surface.write_target(&Type::MutableReference(Box::new(lamp.clone()))),
            Some(&lamp)
        );
        for other in ["Crate", "HashSet", "Rc"] {
            assert_eq!(
                surface.write_target(&of(other)),
                None,
                "{other} declares no `deref_mut`"
            );
        }
        assert_eq!(surface.write_target(&lamp), None);
    }

    /// The row is what decides: another type with the row is walked through, and `Box` without it is not.
    #[test]
    fn a_changed_row_changes_the_answer() {
        let row = "pub trait Crate<T> {\n    fn deref_mut(&mut self) -> &mut T;\n}\n";
        let surface = CoreSurface::parse_source(row);
        assert_eq!(
            surface.write_target(&of("Crate")),
            Some(&Type::Custom("Lamp".to_string()))
        );
        assert_eq!(surface.write_target(&of("Box")), None);
    }
}
