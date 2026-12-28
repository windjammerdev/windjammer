//! The compiled build of a hybrid package: a Windjammer sibling its Rust half names must be in
//! its Cargo.toml.

use super::cargo::{toml_str, written_deps};
use crate::package::own_rust::{
    module_files, rust_absolute_roots, rust_declared_mods, rust_path_roots,
};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn norm(n: &str) -> String {
    n.replace('-', "_")
}

/// The crate names the package's Cargo.toml names, under either spelling (a renamed
/// `package = ".."` too).
fn manifest_names(pkg_dir: &Path, cargo: &toml::Value) -> BTreeSet<String> {
    let mut named: BTreeSet<String> = written_deps(pkg_dir, cargo)
        .keys()
        .map(|n| norm(n))
        .collect();
    named.extend(
        cargo
            .get("dependencies")
            .and_then(|d| d.as_table())
            .into_iter()
            .flatten()
            .filter_map(|(_, spec)| spec.get("package")?.as_str().map(norm)),
    );
    named
}

/// The first path segments the package's Rust files use that are not modules the package declares
/// itself; an absolute path (`::name`) always names a crate.
fn used_roots(pkg_dir: &Path, cargo: &toml::Value) -> BTreeSet<String> {
    let lib = cargo
        .get("lib")
        .and_then(|l| l.get("path"))
        .and_then(|p| p.as_str())
        .unwrap_or("src/lib.rs");
    let files: Vec<PathBuf> = std::iter::once(pkg_dir.join(lib))
        .chain(
            module_files(&pkg_dir.join(lib))
                .0
                .into_iter()
                .map(|(f, _)| f),
        )
        .collect();
    // a first segment that names a module the package declares is that module, not a dependency
    let local: BTreeSet<String> = files.iter().flat_map(|f| rust_declared_mods(f)).collect();
    files
        .iter()
        .flat_map(|f| rust_path_roots(f))
        .filter(|r| !local.contains(r))
        .chain(files.iter().flat_map(|f| rust_absolute_roots(f)))
        .collect()
}

/// The compiled build of a hybrid package (its own Cargo.toml, a Rust half) links only what that
/// Cargo.toml names. The error for the declared Windjammer sibling its Rust files name (`use
/// types::Key;`) while the manifest does not, with the line to add; `None` when every such sibling
/// is declared (under any spelling) or the package is not a hybrid one. The interpreter links such
/// a sibling itself.
pub(crate) fn undeclared_sibling_error(pkg_dir: &Path) -> Option<String> {
    let cargo: toml::Value = std::fs::read_to_string(pkg_dir.join("Cargo.toml"))
        .ok()?
        .parse()
        .ok()?;
    let cfg = crate::config::WjConfig::load_from_file(&pkg_dir.join("wj.toml")).ok()?;
    let named = manifest_names(pkg_dir, &cargo);
    let used = used_roots(pkg_dir, &cargo);
    let mut deps: Vec<_> = cfg.dependencies.iter().collect();
    deps.sort_by(|a, b| a.0.cmp(b.0));
    for (name, spec) in deps {
        let crate::config::DependencySpec::Detailed {
            path: Some(path), ..
        } = spec
        else {
            continue;
        };
        let path = crate::package::graph::expand_path_vars(path).unwrap_or_else(|_| path.clone());
        let dir = pkg_dir.join(&path);
        let key = norm(name);
        if !dir.join("wj.toml").is_file()
            || dir.join("Cargo.toml").is_file()
            || !used.contains(&key)
            || named.contains(&key)
        {
            continue;
        }
        let declared = std::fs::read_to_string(dir.join("gen").join("Cargo.toml"))
            .ok()
            .and_then(|m| m.parse::<toml::Value>().ok())
            .and_then(|m| m.get("package")?.get("name")?.as_str().map(str::to_string))
            .filter(|d| *d != key);
        let rename = declared
            .map(|d| format!("package = {}, ", toml_str(&d)))
            .unwrap_or_default();
        let gen = format!("{}/gen", path.trim_end_matches('/'));
        return Some(format!(
            "this package's Rust code uses the Windjammer package '{key}' but its Cargo.toml does \
             not declare it; add under [dependencies]: {key} = {{ {rename}path = {} }}",
            toml_str(&gen)
        ));
    }
    None
}
