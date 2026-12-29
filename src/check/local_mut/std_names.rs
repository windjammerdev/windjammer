//! Which std type a name of the program means: `TcpStream` after `use std::net::TcpStream` (or through an alias, a glob, a
//! `pub use` of another file), `net::TcpStream`, `std::net::TcpStream`. The answer is the type's one name
//! (`std::net::TcpStream`, `typing::std_receivers`), so a std type and a program's own type of the same name are never
//! taken for each other, and the methods std declares decide what a call on it changes.

use crate::check::front::Parsed;
use crate::ir::stdlib_tables::std_receivers;
use crate::parser::ast::core::FunctionDecl;
use crate::parser::Type;
use crate::resolve::{self, Collected, DefId, DefKind, Found, ParsedFile};
use crate::typing::std_receivers::{applied, rename, StdType};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// The std type a full path names (`std::net::TcpStream`).
pub fn std_type(path: &str) -> Option<&'static StdType> {
    path.starts_with("std::")
        .then(|| std_receivers().named(path))
        .flatten()
}

/// A name in the module it is written in.
type Written = (DefId, String);

/// The scopes of the program's files. Empty for a program that does not name std.
#[derive(Default)]
pub struct StdNames<'a> {
    scopes: Option<Collected<'a>>,
    /// The module each file is.
    files: HashMap<String, DefId>,
    /// The module each function is declared in, by the declaration's address.
    functions: HashMap<usize, DefId>,
    /// The same by file, type and name, for a copy of the declaration (the analyzer's). `None`: modules written in the
    /// file declare it more than once.
    copies: HashMap<(DefId, Option<String>, String), Option<DefId>>,
    known: RefCell<HashMap<Written, Option<&'static str>>>,
}

fn address(decl: &FunctionDecl<'_>) -> usize {
    std::ptr::from_ref(decl).cast::<()>() as usize
}

impl<'a> StdNames<'a> {
    /// `root`: the program the files belong to, which places each of them in the module tree.
    pub fn of(parsed: &[&'a Parsed], root: Option<&Path>) -> StdNames<'a> {
        // every path into std names it somewhere in the program
        if !parsed.iter().any(|p| p.text.contains("std")) {
            return StdNames::default();
        }
        let inputs = match root {
            Some(root) => crate::check::effects::resolver_inputs(root, parsed),
            None => parsed
                .iter()
                .map(|p| {
                    ParsedFile::new(
                        resolve::module_path_from_file(Path::new(""), Path::new(&p.file)),
                        PathBuf::from(&p.file),
                        &p.program,
                    )
                })
                .collect(),
        };
        let scopes = resolve::collect_scopes(&inputs);
        let module = |i: &ParsedFile<'_>| scopes.module_at(&i.module_path);
        let files = parsed
            .iter()
            .zip(&inputs)
            .filter_map(|(p, i)| Some((p.file.clone(), module(i)?)))
            .collect();
        let mut names = StdNames {
            files,
            ..StdNames::default()
        };
        let of_files: HashSet<DefId> = names.files.values().copied().collect();
        for (id, decl) in &scopes.decls {
            let module = scopes.defs.get(*id).module;
            names.functions.insert(address(decl), module);
            let Some(file) = std::iter::successors(Some(module), |m| scopes.parent_of(*m))
                .find(|m| of_files.contains(m))
            else {
                continue;
            };
            let known = names
                .copies
                .entry((file, decl.parent_type.clone(), decl.name.clone()))
                .or_insert(Some(module));
            if *known != Some(module) {
                *known = None;
            }
        }
        names.scopes = Some(scopes);
        names
    }

    pub fn module_of_file(&self, file: &str) -> Option<DefId> {
        self.files.get(file).copied()
    }

    /// The module `mod name { .. }` of `module`.
    pub fn inline(&self, module: Option<DefId>, name: &str) -> Option<DefId> {
        self.scopes.as_ref()?.child_module_named(module?, name)
    }

    pub fn module_of_function(&self, decl: &FunctionDecl<'_>) -> Option<DefId> {
        self.functions.get(&address(decl)).copied()
    }

    /// [`Self::module_of_function`] for a copy of a declaration of `file`.
    pub fn module_of_copy(&self, file: &str, decl: &FunctionDecl<'_>) -> Option<DefId> {
        *self.copies.get(&(
            self.module_of_file(file)?,
            decl.parent_type.clone(),
            decl.name.clone(),
        ))?
    }

    /// The one name of the std type `written` means in `module`; `None` for anything else, and where it could mean
    /// more than one thing.
    pub fn named(&self, module: Option<DefId>, written: &str) -> Option<&'static str> {
        let (scopes, module) = (self.scopes.as_ref()?, module?);
        let written = written.split('<').next().unwrap_or(written);
        let key = (module, written.to_string());
        if let Some(known) = self.known.borrow().get(&key) {
            return *known;
        }
        let segs: Vec<String> = written.split("::").map(str::to_string).collect();
        let found = resolved(scopes, module, &segs, ALIASES);
        self.known.borrow_mut().insert(key, found);
        found
    }

    /// `t` as written in `module`, with every std type under its one name.
    pub fn see(&self, module: Option<DefId>, t: &Type) -> Type {
        if self.scopes.is_none() || module.is_none() {
            return t.clone();
        }
        rename(t, &|n, args| {
            self.named(module, n)
                .map(|path| applied(path.to_string(), args))
        })
    }
}

/// How many type aliases of the program are followed (`type Conn = TcpStream`).
const ALIASES: usize = 8;

fn resolved(
    scopes: &Collected<'_>,
    module: DefId,
    segs: &[String],
    aliases: usize,
) -> Option<&'static str> {
    match scopes.resolve_type_path(module, segs).as_slice() {
        [Found::External(path)] => std_type(&path.join("::")).map(|t| t.path.as_str()),
        [Found::Def(id)] => {
            let def = scopes.defs.get(*id);
            let target = def
                .alias_target
                .as_ref()
                .filter(|_| def.kind == DefKind::TypeAlias && aliases > 0)?;
            resolved(
                scopes,
                def.module,
                &target.split("::").map(str::to_string).collect::<Vec<_>>(),
                aliases - 1,
            )
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every `&mut self` a std file writes is a method the check knows: none is lost in a signature the parser does not
    /// take or in an `impl` that is not read.
    #[test]
    fn no_changing_receiver_of_std_is_lost() {
        let written: Vec<String> = crate::stdlib_scanner::embedded_sources::embedded_std_wj()
            .iter()
            .flat_map(|(path, text)| {
                text.lines()
                    .map(|l| (path.clone(), l.trim().to_string()))
                    .collect::<Vec<_>>()
            })
            .filter(|(_, l)| !l.starts_with("//") && l.contains("(&mut self"))
            .map(|(path, l)| format!("{path}: {l}"))
            .collect();
        let known = std_receivers()
            .all()
            .flat_map(|t| t.methods())
            .filter(|(_, c)| c.changes_receiver)
            .count();
        assert!(
            known > 0 && known == written.len(),
            "{known} known, written: {written:#?}"
        );
    }

    #[test]
    fn a_std_type_is_named_by_its_module() {
        assert_eq!(
            std_type("std::net::TcpStream").map(|t| t.path.as_str()),
            Some("std::net::TcpStream")
        );
        assert_eq!(
            std_type("std::sync::atomic::AtomicI64").map(|t| t.path.as_str()),
            Some("std::sync::AtomicI64")
        );
        for other in [
            "TcpStream",
            "net::TcpStream",
            "app::net::TcpStream",
            "std::net::Missing",
            "std::collections::HashMap",
            "std::net",
        ] {
            assert!(std_type(other).is_none(), "{other}");
        }
    }
}
