//! The std names of a parsed program, resolved: what `use std::math::sqrt as root` renames is spelled as std spells it
//! (`resolve::by_std_path`), and a name that a module re-exports from std (`pub use std::math::sqrt as root`) is that std
//! item in every module that imports it, whether the module is the program's or a dependency's (`resolve::StdReexports`).
//! The builds ask here for a program before anything else looks at it.

use super::sources::wj_files_under;
use crate::parser::Program;
use crate::resolve::{module_path_from_file, with_std_names_resolved, ModuleFile, StdReexports};
use std::path::{Path, PathBuf};

/// `program` with the std items that it renames under std's own names.
pub fn resolved(program: Program<'static>) -> Program<'static> {
    crate::resolve::by_std_path(program)
}

/// A source file with re-exports: the module path its package starts at, its own, and what it holds.
struct Module {
    package: Vec<String>,
    path: Vec<String>,
    program: Program<'static>,
}

/// `file` parsed, when it can hold a re-export at all.
fn read(package: Vec<String>, path: Vec<String>, file: &Path) -> Option<Module> {
    let source = std::fs::read_to_string(file)
        .ok()
        .filter(|s| s.contains("pub use"))?;
    let tokens = crate::lexer::Lexer::new(&source).tokenize_with_locations();
    let program = crate::parser::Parser::new(tokens).parse().ok()?;
    Some(Module {
        package,
        path,
        program,
    })
}

/// The modules with re-exports of the dependencies `packages`: (crate name, source folder).
fn dependency_modules(packages: &[(String, PathBuf)]) -> Vec<Module> {
    let mut out = Vec::new();
    for (name, root) in packages {
        let package = vec![name.clone()];
        for file in wj_files_under(root).unwrap_or_default() {
            let path = package
                .iter()
                .cloned()
                .chain(module_path_from_file(root, &file))
                .collect();
            out.extend(read(package.clone(), path, &file));
        }
    }
    out
}

fn views(modules: &[Module]) -> impl Iterator<Item = ModuleFile<'_>> + Clone {
    modules.iter().map(|m| ModuleFile {
        package: &m.package,
        module: &m.path,
        program: &m.program,
    })
}

/// Resolve the std names, renamed or re-exported, in every file of a package build, whose dependencies are `packages`.
pub fn resolve_library(
    sources: &[(PathBuf, String)],
    root: &Path,
    packages: &[(String, PathBuf)],
    programs: &mut [Program<'static>],
) {
    let canonical =
        |file: &Path| std::fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
    let paths: Vec<Vec<String>> = sources
        .iter()
        .map(|(file, _)| module_path_from_file(root, &canonical(file)))
        .collect();
    let dependencies = dependency_modules(packages);
    let resolved: Vec<_> = {
        let own = programs
            .iter()
            .zip(&paths)
            .map(|(program, module)| ModuleFile {
                package: &[],
                module,
                program,
            });
        let reexports = StdReexports::of(own.clone().chain(views(&dependencies)));
        own.map(|file| with_std_names_resolved(file, &reexports))
            .collect()
    };
    for (program, resolved) in programs.iter_mut().zip(resolved) {
        if let Some(resolved) = resolved {
            *program = resolved;
        }
    }
}

/// Resolve the std names, renamed or re-exported, in the module `module` of a script build. `modules` are the files of
/// that build with their module paths, `packages` its dependencies.
pub fn resolve_script(
    modules: &[(Vec<String>, PathBuf)],
    packages: &[(String, PathBuf)],
    module: &[String],
    program: Program<'static>,
) -> Program<'static> {
    let mut sources: Vec<Module> = modules
        .iter()
        .filter_map(|(path, file)| read(Vec::new(), path.clone(), file))
        .collect();
    sources.extend(dependency_modules(packages));
    let reexports = StdReexports::of(views(&sources));
    with_std_names_resolved(
        ModuleFile {
            package: &[],
            module,
            program: &program,
        },
        &reexports,
    )
    .unwrap_or(program)
}
