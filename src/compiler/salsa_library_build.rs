//! Library build entry point (`wj build --library`, and any build of more than one file).
//!
//! The build parses through the caller's [`CompilerDatabase`]: a file whose text has not changed since that
//! database's previous build reuses its parse. The cross-file analysis passes run on every file each build.

use crate::compiler::library_multipass::build_library_multipass;
use crate::compiler_config::CompilerConfig;
use crate::compiler_database::CompilerDatabase;
use crate::metadata::CrateMetadata;
use crate::CompilationTarget;
use anyhow::Result;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Build a multi-file library, then drop generated sibling modules that no longer have a source.
#[allow(clippy::too_many_arguments)]
pub fn build_library(
    db: &mut CompilerDatabase,
    wj_files: &[PathBuf],
    base_path: &Path,
    output: &Path,
    target: CompilationTarget,
    library: bool,
    enable_lint: bool,
    external_paths: &HashMap<String, PathBuf>,
    crate_metadata: CrateMetadata,
    config: &CompilerConfig,
) -> Result<()> {
    let built = build_library_multipass(
        db,
        wj_files,
        base_path,
        output,
        target,
        library,
        enable_lint,
        external_paths,
        crate_metadata,
        config,
    );
    if built.is_ok() {
        super::dependency_resolution::drop_unbuilt_sibling_modules(output, base_path, wj_files);
    }
    built
}
