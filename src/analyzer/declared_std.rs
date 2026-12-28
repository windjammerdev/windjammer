//! What std declares about a type (`std/rust_core.wji`), for the analyzer: the declaration decides, never the type's name.

use crate::parser::Type;
use crate::typing::core_surface::CoreSurface;

/// `std/rust_core.wji` parsed once per process (kept with the stdlib registry, like the other derived tables): the
/// analyzer, the numeric solver's session copy, the portable backends and the Rust backend read the same parse.
pub(crate) fn core_surface() -> &'static CoreSurface {
    struct Core(CoreSurface);
    &super::SignatureRegistry::stdlib()
        .derived()
        .get_or_build(|| Core(CoreSurface::parse()))
        .0
}

/// [`CoreSurface::write_target`] of the shared surface.
pub(crate) fn write_target(ty: &Type) -> Option<&Type> {
    core_surface().write_target(ty)
}
