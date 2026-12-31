//! Where the windjammer-ecosystem checkout is, by the repository's rule: a set `WJ_ECOSYSTEM` is the only
//! candidate (it must hold `packages/`, else that is an error and never a silent fallback); unset or empty, the
//! `windjammer-ecosystem/` checkout at the repository root. Include with
//! `#[path = "common/ecosystem.rs"] mod ecosystem;`.
#![allow(dead_code)]

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// `Ok(Some(dir))` when found, `Ok(None)` when `WJ_ECOSYSTEM` is unset and the root has no checkout, `Err` when
/// `WJ_ECOSYSTEM` is set but has no `packages/` directory.
pub fn ecosystem_from(env: Option<&OsStr>, root: &Path) -> Result<Option<PathBuf>, String> {
    if let Some(v) = env.filter(|v| !v.is_empty()) {
        let dir = PathBuf::from(v);
        return if dir.join("packages").is_dir() {
            Ok(Some(dir))
        } else {
            Err(format!(
                "WJ_ECOSYSTEM is set but has no packages/ directory: {}",
                dir.display()
            ))
        };
    }
    let at_root = root.join("windjammer-ecosystem");
    Ok(at_root.join("packages").is_dir().then_some(at_root))
}

/// [`ecosystem_from`] with the process environment.
pub fn ecosystem(root: &Path) -> Result<Option<PathBuf>, String> {
    ecosystem_from(std::env::var_os("WJ_ECOSYSTEM").as_deref(), root)
}
