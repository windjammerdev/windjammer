//! The std names of a build's programs (`module_system::std_names`), with the dependencies that can pass one on.

use crate::module_system::{project::find_manifest_dir, std_names};
use crate::package::graph::{self, DepKind};
use crate::parser::Program;
use std::path::{Path, PathBuf};

/// The Windjammer dependencies of the package `source` belongs to: crate name and source folder.
fn dependencies(source: &Path) -> Vec<(String, PathBuf)> {
    let nodes = find_manifest_dir(source)
        .and_then(|dir| graph::resolve(&dir).ok())
        .unwrap_or_default();
    nodes
        .iter()
        .filter(|n| n.kind == DepKind::Windjammer)
        .filter_map(|n| Some((n.crate_name(), n.source_root()?)))
        .collect()
}

/// Resolve the std names in every file of the package build of `root`.
pub(super) fn resolve_library(
    sources: &[(PathBuf, String)],
    root: &Path,
    programs: &mut [Program<'static>],
) {
    std_names::resolve_library(sources, root, &dependencies(root), programs);
}

/// Resolve the std names in the module `module` of the script build of `entry`, whose files are `modules`.
pub(super) fn resolve_script(
    modules: &[(Vec<String>, PathBuf)],
    entry: &Path,
    module: &[String],
    program: Program<'static>,
) -> Program<'static> {
    std_names::resolve_script(modules, &dependencies(entry), module, program)
}
