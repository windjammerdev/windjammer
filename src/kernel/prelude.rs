//! The kernel prelude: device builtins declared in Windjammer. The front end decides whether a call
//! is a builtin, and whether a type is device memory, by reading these declarations, never by
//! matching names of its own.

use crate::parser::{Item, Type};
use std::collections::{BTreeMap, BTreeSet};

/// The prelude source. Parsed per call (no global caches).
pub const SOURCE: &str = "\
// Kernel prelude: the builtins a device function may call.

// The memory scope a barrier orders.
enum Scope {
    Group,
    Device,
}

// Device memory holding elements of type T.
extern struct Buffer<T> {}

// The global index of this lane.
extern fn lane_id() -> u32

// The index of this lane's workgroup.
extern fn group_id() -> u32

// The index of this lane inside its workgroup.
extern fn lane_in_group() -> u32

// The number of lanes in a workgroup.
extern fn group_size() -> u32

// Wait until every lane of the scope reaches this point.
extern fn barrier(scope: Scope)
";

/// A builtin's declared signature.
#[derive(Debug, Clone, PartialEq)]
pub struct Builtin {
    pub params: Vec<Type>,
    pub ret: Option<Type>,
}

/// The prelude's declarations, owned.
#[derive(Debug, Clone, Default)]
pub struct Prelude {
    pub fns: BTreeMap<String, Builtin>,
    /// Payload-free enums and their variants.
    pub enums: BTreeMap<String, Vec<String>>,
    /// Device memory types (extern structs with one type parameter).
    pub memory: BTreeSet<String>,
}

impl Prelude {
    /// Parse [`SOURCE`]. The prelude is part of the compiler, so a parse failure is a compiler bug.
    pub fn load() -> Prelude {
        let tokens = crate::lexer::Lexer::new(SOURCE).tokenize_with_locations();
        let mut parser = crate::parser::Parser::new(tokens);
        let program = parser
            .parse()
            .unwrap_or_else(|e| panic!("the kernel prelude does not parse: {e}"));
        let mut p = Prelude::default();
        for item in &program.items {
            match item {
                Item::Function { decl, .. } => {
                    let params = decl.parameters.iter().map(|q| q.type_.clone()).collect();
                    p.fns.insert(
                        decl.name.clone(),
                        Builtin {
                            params,
                            ret: decl.return_type.clone(),
                        },
                    );
                }
                Item::Enum { decl, .. } => {
                    p.enums.insert(
                        decl.name.clone(),
                        decl.variants.iter().map(|v| v.name.clone()).collect(),
                    );
                }
                Item::Struct { decl, .. } if decl.is_extern && decl.type_params.len() == 1 => {
                    p.memory.insert(decl.name.clone());
                }
                _ => {}
            }
        }
        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_prelude_declares_the_core_builtins() {
        let p = Prelude::load();
        for f in [
            "lane_id",
            "group_id",
            "lane_in_group",
            "group_size",
            "barrier",
        ] {
            assert!(p.fns.contains_key(f), "{f}");
        }
        assert_eq!(
            p.enums.get("Scope"),
            Some(&vec!["Group".to_string(), "Device".to_string()])
        );
        assert!(p.memory.contains("Buffer"));
        assert_eq!(p.fns["barrier"].params.len(), 1);
        assert_eq!(p.fns["barrier"].ret, None);
    }
}
