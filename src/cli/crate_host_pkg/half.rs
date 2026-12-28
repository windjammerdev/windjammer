//! The steps `package_half` takes, one function each: parse the package's `.wj` sources, make the
//! signatures of one Rust module, note the modules the host compiles out, add the `ffi` directory's
//! externs, and write the crate's manifest.

use super::cargo::{dependency_lines, feature_lines, target_dependencies};
use super::*;
use crate::interpreter::crate_host::sig::{crate_fn_sig_in, Opaque, Pass};
use crate::package::own_rust::wj_files;

/// One `.wj` source of a package: its path, its parse, and whether it mentions `extern`.
pub(super) type Parsed = (PathBuf, &'static crate::parser::Program<'static>, bool);

/// Every `.wj` of the package, parsed once. One that does not parse (a fixture, on purpose) is a note,
/// not an error.
pub(super) fn parse_package(dir: &Path, out: &mut PkgHalves) -> Vec<Parsed> {
    let mut parsed: Vec<Parsed> = Vec::new();
    for f in wj_files(dir) {
        let Ok(src) = std::fs::read_to_string(&f) else {
            continue;
        };
        match parse_wj(&f, &src) {
            Ok(p) => parsed.push((f, p, src.contains("extern"))),
            Err(e) => out.notes.push(format!(
                "`{}` does not parse ({e}), so the `crate::` modules it names are not mounted",
                f.display()
            )),
        }
    }
    parsed
}

/// The signatures of the functions of the Rust module `module` (the file `file` in `parent`) of the
/// package `krate`, or `None` when its surface cannot be generated (the reason is recorded).
pub(super) fn module_sigs(
    krate: &str,
    dir_name: &str,
    module: &str,
    file: &Path,
    parent: &Path,
    features: &BTreeSet<String>,
    out: &mut PkgHalves,
) -> Option<Vec<CrateFnSig>> {
    let mut sigs = Vec::new();
    let source = crate::package::rust_surface_gen::CrateSource {
        name: krate.to_string(),
        package: krate.to_string(),
        version: "0.0.0".into(),
        dir: parent.to_path_buf(),
        lib: file
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default(),
        features: features.clone(),
    };
    let generated = match crate::package::rust_surface_gen::generate(&source) {
        Ok(g) => g,
        Err(e) => {
            out.skipped
                .push(format!("`crate::{module}` of `{krate}`: {e}"));
            return None;
        }
    };
    let text = crate::package::rust_surface_gen::render(
        &generated,
        crate::package::rust_surface_gen::Mode::Cache,
        None,
    );
    let surface = crate::package::rust_surface::parse_surface(krate, file.to_path_buf(), text);
    let bytes = crate::interpreter::crate_host::sig::byte_monomorphs(&surface.text);
    let scope = Opaque {
        krate,
        types: &[],
        self_ty: None,
    };
    for f in &surface.fns {
        match crate_fn_sig_in(&scope, f) {
            Ok(mut sig) => {
                if let Some((_, names)) = bytes.iter().find(|(n, _)| *n == sig.name) {
                    sig.bytes_or_str = sig
                        .params
                        .iter()
                        .enumerate()
                        .filter(|(_, (p, _, _))| names.contains(p))
                        .map(|(i, _)| i)
                        .collect();
                }
                sig.call = Some(format!("::{dir_name}::{module}::{}", sig.name));
                sig.name = format!("{module}::{}", sig.name);
                sigs.push(sig);
            }
            Err(why) => out.skipped.push(why),
        }
    }
    Some(sigs)
}

/// A module no declaration of which is compiled in has no functions the interpreter can call: say so.
pub(super) fn gated_off_notes(
    gated_off: &[(&RustMod, Cfg)],
    seeded: &BTreeSet<&str>,
    krate: &str,
    out: &mut PkgHalves,
) {
    for (m, gate) in gated_off
        .iter()
        .filter(|(m, _)| !seeded.contains(m.name.as_str()))
    {
        let why = match gate {
            Cfg::Unknown(w) => format!(
                "its gate `{w}` cannot be decided for the host (it depends \
                on something other than the default features and the target), so no signatures \
                    are made for it"
            ),
            _ => "it is compiled out of the host (its default features and the target of this \
                machine turn it off)"
                .to_string(),
        };
        let note = format!(
            "`crate::{}` of `{krate}` ({}): {why}, so the interpreter cannot call its functions",
            m.name,
            m.cfg.join(" ")
        );
        if !out.notes.contains(&note) {
            out.notes.push(note);
        }
    }
}

/// What the `ffi` directory of a package adds to its crate.
#[derive(Default)]
pub(super) struct FfiHalf {
    pub lib_rs: String,
    pub inputs: Vec<PathBuf>,
    pub sigs: Vec<CrateFnSig>,
}

/// `extern fn`s whose bodies the package's `ffi` directory provides (the compiled test build mounts
/// the same one).
pub(super) fn ffi_half(
    krate: &str,
    dir: &Path,
    dir_name: &str,
    parsed: &[Parsed],
    out: &mut PkgHalves,
) -> FfiHalf {
    let mut half = FfiHalf::default();
    let ffi_dir = [dir.join("ffi"), dir.join("src").join("ffi")]
        .into_iter()
        .find(|d| d.join("mod.rs").is_file());
    if let Some(ffi_dir) = ffi_dir {
        let programs: Vec<_> = parsed
            .iter()
            .filter(|(_, _, ext)| *ext)
            .map(|(_, p, _)| *p)
            .collect();
        let mut decls = Vec::new();
        let mut extern_sigs = Vec::new();
        for d in externs(&programs) {
            match crate_fn_sig_in(
                &Opaque {
                    krate,
                    types: &[],
                    self_ty: None,
                },
                d,
            ) {
                Ok(mut sig) => {
                    sig.params.iter_mut().for_each(|(_, p, _)| *p = Pass::Owned);
                    sig.effects = None;
                    sig.call = Some(format!("::{dir_name}::__wj_extern::{}", d.name));
                    sig.ffi = Some(d.name.clone());
                    sig.name = format!("extern::{}", d.name);
                    decls.push(d);
                    extern_sigs.push(sig);
                }
                Err(why) => out.skipped.push(format!("extern {why}")),
            }
        }
        let mod_rs = ffi_dir.join("mod.rs");
        if is_build_output(&mod_rs) && !decls.is_empty() {
            let lost = format!("`{krate}`'s {} `extern fn`(s) have no body the interpreter can call [ffi.extern_fn]", decls.len());
            out.notes.push(build_output_note(
                &mod_rs,
                &lost,
                "`ffi/*.rs` without a generated mod.rs",
            ));
        } else if !decls.is_empty() {
            half.lib_rs.push_str(&format!(
                "#[path = {:?}]\npub mod ffi;\n",
                mod_rs.display().to_string()
            ));
            half.lib_rs.push_str(&extern_shims(&decls, &extern_sigs));
            rs_files(&ffi_dir, &mut half.inputs);
            half.sigs.extend(extern_sigs);
        }
    }
    half
}

/// The generated `Cargo.toml` of a package crate: its dependencies (and this compiler's runtime when
/// the `sources` use it), the target tables, and the feature table.
pub(super) fn cargo_manifest(
    dir: &Path,
    dir_name: &str,
    cargo: &toml::Value,
    feature_table: &std::collections::BTreeMap<String, Vec<String>>,
    sources: &[String],
) -> String {
    let mut cargo_toml = format!(
        "[package]\nname = {}\nversion = \"0.0.0\"\nedition = \"2021\"\n\
        publish = false\n\n[lib]\npath = \"lib.rs\"\n\n[dependencies]\n",
        toml_str(dir_name)
    );
    for line in dependency_lines(dir, cargo, sources) {
        cargo_toml.push_str(&line);
        cargo_toml.push('\n');
    }
    for (key, lines) in target_dependencies(dir, cargo) {
        cargo_toml.push_str(&format!("\n[target.{}.dependencies]\n", toml_str(&key)));
        for line in lines {
            cargo_toml.push_str(&line);
            cargo_toml.push('\n');
        }
    }
    if !feature_table.is_empty() {
        cargo_toml.push_str("\n[features]\n");
        for line in feature_lines(feature_table) {
            cargo_toml.push_str(&line);
            cargo_toml.push('\n');
        }
    }
    cargo_toml
}
