//! What the generator of one file of a package learns from the package's other files.

use crate::codegen::rust::pattern_constants::PackageConstants;
use crate::codegen::rust::CodeGenerator;
use crate::embedded_assets::is_std_source;
use crate::parser::Program;
use crate::resolve::PackageTraitNames;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The files of a package build, index for index, and what is decided once over all of them.
pub(crate) struct PackageScope<'a> {
    source_root: &'a Path,
    sources: &'a [(PathBuf, String)],
    programs: &'a [Program<'static>],
    /// Type name -> the modules that declare it.
    type_defining_modules: HashMap<String, Vec<Vec<String>>>,
    constants: PackageConstants<'a>,
    trait_names: Arc<PackageTraitNames>,
}

impl<'a> PackageScope<'a> {
    pub(crate) fn new(
        source_root: &'a Path,
        sources: &'a [(PathBuf, String)],
        programs: &'a [Program<'static>],
        type_defining_modules: HashMap<String, Vec<Vec<String>>>,
    ) -> Self {
        let modules = sources.iter().zip(programs).map(|((file, _), program)| {
            let module = crate::resolve::module_path_from_file(source_root, file);
            (module, file.as_path(), program)
        });
        // a build reads the std modules it needs beside the program's files
        let std: HashSet<&Path> = sources
            .iter()
            .filter(|(_, text)| is_std_source(text))
            .map(|(file, _)| file.as_path())
            .collect();
        let constants = PackageConstants::new(modules, |file| std.contains(file));
        PackageScope {
            source_root,
            sources,
            programs,
            type_defining_modules,
            constants,
            trait_names: Arc::default(),
        }
    }

    /// The scope with what the trait names of its files mean.
    pub(crate) fn with_trait_names(mut self, trait_names: Arc<PackageTraitNames>) -> Self {
        self.trait_names = trait_names;
        self
    }
}

impl CodeGenerator<'_> {
    /// `program` is the file this generator writes: the types, extension traits and constants the package declares for it.
    /// Call it once the enum variants and the numeric inference of the build are set.
    pub(crate) fn enter_package(&mut self, package: &PackageScope<'_>, program: &Program<'_>) {
        self.set_package_scope(
            &package.type_defining_modules,
            package.sources,
            package.programs,
        );
        self.set_package_trait_names(package.trait_names.clone());
        let module =
            crate::resolve::module_path_from_file(package.source_root, &self.current_wj_file);
        self.set_pattern_constants(&package.constants, &module, program);
    }
}
