//! The host manifest's dependency and feature text: how a package's `Cargo.toml` is read and written into the
//! generated host crate (dependency tables, target tables, the runtime line, the feature table).
//! Split out of `crate_host_pkg` so each file stays one responsibility under the file-length ratchet.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// A string as TOML text (quoted and escaped), the one writer for every string that lands in a host manifest.
pub(super) fn toml_str(s: &str) -> String {
    toml::Value::String(s.to_string()).to_string()
}

/// A TOML value written inline (`{ path = "..", features = [..] }`).
pub(super) fn inline(v: &toml::Value) -> String {
    match v {
        toml::Value::String(s) => toml_str(s),
        toml::Value::Integer(i) => i.to_string(),
        toml::Value::Float(f) => f.to_string(),
        toml::Value::Boolean(b) => b.to_string(),
        toml::Value::Datetime(d) => d.to_string(),
        toml::Value::Array(a) => {
            format!("[{}]", a.iter().map(inline).collect::<Vec<_>>().join(", "))
        }
        toml::Value::Table(t) => format!(
            "{{ {} }}",
            t.iter()
                .map(|(k, v)| format!("{k} = {}", inline(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// Is the Cargo dependency `name` one the generated crate does not carry: a Windjammer package (its Rust is generated)
/// or `windjammer-runtime` (replaced by this compiler's runtime)?
pub(super) fn dep_dropped(pkg_dir: &Path, name: &str, spec: &toml::Value) -> bool {
    name == "windjammer-runtime"
        || spec
            .get("path")
            .and_then(|p| p.as_str())
            .is_some_and(|p| pkg_dir.join(p).join("wj.toml").is_file())
}

/// The lines of one Cargo dependency table for the generated crate: paths absolute, Windjammer packages left out
/// (their Rust is generated), `windjammer-runtime` left out (replaced by this compiler's runtime).
pub(super) fn table_lines(pkg_dir: &Path, deps: &toml::Table) -> Vec<String> {
    let mut lines = Vec::new();
    for (name, spec) in deps {
        if dep_dropped(pkg_dir, name, spec) {
            continue;
        }
        let mut spec = spec.clone();
        if let Some(t) = spec.as_table_mut() {
            if let Some(p) = t
                .get("path")
                .and_then(|p| p.as_str())
                .map(|p| pkg_dir.join(p))
            {
                let abs = std::fs::canonicalize(&p).unwrap_or(p);
                t.insert(
                    "path".into(),
                    toml::Value::String(abs.display().to_string()),
                );
            }
        }
        lines.push(format!("{name} = {}", inline(&spec)));
    }
    lines
}

/// The package's `[target.<key>.dependencies]` tables for the generated crate: `(key, lines)`.
pub(super) fn target_dependencies(
    pkg_dir: &Path,
    cargo: &toml::Value,
) -> Vec<(String, Vec<String>)> {
    let Some(targets) = cargo.get("target").and_then(|t| t.as_table()) else {
        return Vec::new();
    };
    targets
        .iter()
        .filter_map(|(key, t)| {
            Some((
                key.clone(),
                table_lines(pkg_dir, t.get("dependencies")?.as_table()?),
            ))
        })
        .filter(|(_, lines)| !lines.is_empty())
        .collect()
}

/// The dependencies the generated Cargo.toml writes (`[dependencies]` and the target tables), with whether each is
/// optional.
pub(super) fn written_deps(pkg_dir: &Path, cargo: &toml::Value) -> BTreeMap<String, bool> {
    let tables = cargo
        .get("dependencies")
        .and_then(|d| d.as_table())
        .into_iter()
        .chain(
            cargo
                .get("target")
                .and_then(|t| t.as_table())
                .into_iter()
                .flat_map(|t| t.values().filter_map(|t| t.get("dependencies")?.as_table())),
        );
    let mut out = BTreeMap::new();
    for deps in tables {
        for (name, spec) in deps
            .iter()
            .filter(|(n, spec)| !dep_dropped(pkg_dir, n, spec))
        {
            let optional = spec
                .get("optional")
                .and_then(|o| o.as_bool())
                .unwrap_or(false);
            out.insert(name.clone(), optional);
        }
    }
    out
}

/// The `windjammer-runtime` dependency line: this compiler's runtime at `rt` with the features the sources need.
pub(super) fn runtime_line<S: AsRef<str>>(rt: &Path, feats: &[S]) -> String {
    let feats = feats
        .iter()
        .map(|f| toml_str(f.as_ref()))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "windjammer-runtime = {{ path = {}, default-features = false, features = [{feats}] }}",
        toml_str(&rt.display().to_string())
    )
}

/// The package's Cargo `[dependencies]` for the generated crate (see `table_lines`), and this compiler's runtime when
/// the sources use it.
pub(super) fn dependency_lines(
    pkg_dir: &Path,
    cargo: &toml::Value,
    sources: &[String],
) -> Vec<String> {
    let mut lines = cargo
        .get("dependencies")
        .and_then(|d| d.as_table())
        .map(|d| table_lines(pkg_dir, d))
        .unwrap_or_default();
    if sources.iter().any(|s| s.contains("windjammer_runtime")) {
        let rt = crate::cargo_toml::dependency_management::find_windjammer_runtime_path_with(None);
        let map = crate::cargo_toml::runtime_features::FeatureMap::load(&rt);
        let feats = crate::cargo_toml::runtime_features::runtime_features(
            map.as_ref(),
            sources.iter().map(|s| s.as_str()),
        );
        lines.push(runtime_line(&rt, &feats));
    }
    lines
}

/// The features the host crate has on: the closure of `default` over the allowlisted feature table. `x/f` on an
/// optional dependency `x` also enables `x` (its implicit feature), unless some feature names `dep:x` (then `x` is no
/// feature) or the entry is the weak `x?/f`.
pub(super) fn enabled_features(
    cargo: &toml::Value,
    written: &BTreeMap<String, bool>,
) -> BTreeSet<String> {
    let table = feature_table(cargo, written);
    crate::package::rust_surface_gen::locate::enabled_closure(
        vec!["default".to_string()],
        &table,
        |d| written.get(d) == Some(&true),
    )
}

/// The package's `[features]` as the generated Cargo.toml writes them: only what refers to a feature of the table or
/// to a dependency the generated Cargo.toml writes (`dep:x`, `x/f`, `x?/f`, a bare `x` that is an optional
/// dependency's implicit feature) is kept, so the manifest never names what is not there.
pub(super) fn feature_table(
    cargo: &toml::Value,
    written: &BTreeMap<String, bool>,
) -> BTreeMap<String, Vec<String>> {
    let Some(features) = cargo.get("features").and_then(|f| f.as_table()) else {
        return BTreeMap::new();
    };
    let entries = |v: &toml::Value| -> Vec<String> {
        v.as_array()
            .into_iter()
            .flatten()
            .filter_map(|e| e.as_str().map(str::to_string))
            .collect()
    };
    // an optional dependency named by `dep:x` anywhere has no implicit feature `x`
    let explicit: BTreeSet<String> = features
        .values()
        .flat_map(entries)
        .filter_map(|e| e.strip_prefix("dep:").map(str::to_string))
        .collect();
    features
        .iter()
        .map(|(name, v)| {
            let kept = entries(v)
                .into_iter()
                .filter(|e| match e.split_once('/') {
                    Some((dep, _)) => written.contains_key(dep.trim_end_matches('?')),
                    None => match e.strip_prefix("dep:") {
                        Some(dep) => written.get(dep) == Some(&true),
                        None => {
                            features.contains_key(e)
                                || (written.get(e) == Some(&true) && !explicit.contains(e))
                        }
                    },
                })
                .collect();
            (name.clone(), kept)
        })
        .collect()
}

/// `name = [..]` lines for a feature table.
pub(super) fn feature_lines(table: &BTreeMap<String, Vec<String>>) -> Vec<String> {
    table
        .iter()
        .map(|(name, entries)| {
            let key = if name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
            {
                name.clone()
            } else {
                toml_str(name)
            };
            let entries: Vec<String> = entries.iter().map(|e| toml_str(e)).collect();
            format!("{key} = [{}]", entries.join(", "))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_toml_keeps_tables_and_arrays() {
        let v: toml::Value =
            "x = { path = \"/a\", features = [\"web\"], default-features = false }"
                .parse()
                .unwrap();
        let s = inline(v.get("x").unwrap());
        assert!(
            s.contains("path = \"/a\"")
                && s.contains("features = [\"web\"]")
                && s.contains("default-features = false"),
            "{s}"
        );
    }

    #[test]
    fn the_runtime_line_is_valid_toml_for_a_path_with_a_combining_accent() {
        let line = runtime_line(Path::new("/rt/e\u{301}/runtime"), &["web", "fs\\x"]);
        let doc: toml::Value = toml::from_str(&line).unwrap_or_else(|e| panic!("{e}: {line}"));
        let dep = &doc["windjammer-runtime"];
        assert_eq!(dep["path"].as_str(), Some("/rt/e\u{301}/runtime"), "{line}");
        assert_eq!(dep["features"][1].as_str(), Some("fs\\x"), "{line}");
    }

    #[test]
    fn the_feature_allowlist_drops_implicit_features_of_dep_forms_and_dep_forms_of_plain_dependencies(
    ) {
        let cargo: toml::Value = toml::from_str(
            "[features]\nuses_dep = [\"dep:opt\"]\nimplicit = [\"opt\"]\nimplicit2 = [\"opt2\"]\nplain = [\"dep:plain_dep\"]\nunwritten = [\"dep:gone\"]\n",
        )
        .unwrap();
        let written = BTreeMap::from([
            ("opt".to_string(), true),
            ("opt2".to_string(), true),
            ("plain_dep".to_string(), false),
        ]);
        let table = feature_table(&cargo, &written);
        // `dep:opt` exists, so `opt` is no longer an implicit feature and the bare entry is dropped;
        // `opt2` has no `dep:` form, so its implicit feature stays
        assert_eq!(table["uses_dep"], ["dep:opt"]);
        assert!(table["implicit"].is_empty(), "{table:?}");
        assert_eq!(table["implicit2"], ["opt2"]);
        // `dep:` needs an optional, written dependency
        assert!(table["plain"].is_empty(), "{table:?}");
        assert!(table["unwritten"].is_empty(), "{table:?}");
    }

    #[test]
    fn dep_feature_entries_enable_the_optional_dependency_unless_weak_or_plain() {
        let written = BTreeMap::from([
            ("x".to_string(), true),
            ("y".to_string(), false),
            ("z".to_string(), true),
        ]);
        let closure = |features: &str| {
            let cargo: toml::Value =
                toml::from_str(&format!("[features]\ndefault = [\"t\"]\n{features}")).unwrap();
            enabled_features(&cargo, &written)
        };
        // `x/f` on an optional `x` turns on the implicit feature `x`
        let a = closure("t = [\"x/f\"]\n");
        assert!(a.contains("x"), "{a:?}");
        // `x?/f` does not
        let b = closure("t = [\"x?/f\"]\n");
        assert!(!b.contains("x"), "{b:?}");
        // `dep:x` enables the dependency, not a feature named `x`
        let c = closure("t = [\"dep:x\"]\n");
        assert!(!c.contains("x"), "{c:?}");
        // a plain dependency has no feature to enable
        let d = closure("t = [\"y/f\"]\n");
        assert!(!d.contains("y"), "{d:?}");
        // `dep:z` elsewhere removes the implicit feature `z`, so `z/f` does not turn it on
        let e = closure("t = [\"z/f\"]\nu = [\"dep:z\"]\n");
        assert!(!e.contains("z"), "{e:?}");
    }
}
