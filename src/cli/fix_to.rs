//! `wj fix --to V [--from U] [--apply] [--allow-dirty]`: apply the release rule files of `migrations/` for every
//! release in (U, V], oldest first. A dry run by default: it prints what would change (files, rewrites per rule,
//! notes) and writes nothing. `--apply` writes, and refuses a dirty or missing git work tree unless `--allow-dirty`.
//! U defaults to the release of the project's toolchain pin (`[toolchain] wj` in `wj.toml`, or the pin file).

use anyhow::{bail, Result};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::migrations::{apply, chain, parse_version, NoteHit, Rule};
use crate::toolchain::identity::Identity;
use crate::toolchain::pin::{self, PinForm};

type Version = (u64, u64, u64);

/// What `wj fix --to` asked for.
#[derive(Debug, Clone, Default)]
pub struct MigrateOptions {
    pub to: String,
    pub from: Option<String>,
    pub apply: bool,
    pub allow_dirty: bool,
}

/// What `wj fix --to` did (or, in a dry run, would do).
#[derive(Debug, Default)]
pub struct MigrateSummary {
    pub from: String,
    pub to: String,
    pub files_scanned: usize,
    pub files_changed: usize,
    pub rewrites: usize,
    pub notes: usize,
    /// Rewrites per rule id.
    pub by_rule: BTreeMap<String, usize>,
    pub skipped: usize,
}

fn show((a, b, c): Version) -> String {
    format!("{a}.{b}.{c}")
}

fn version_arg(flag: &str, v: &str) -> Result<Version> {
    parse_version(v).ok_or_else(|| {
        anyhow::anyhow!("{flag} {v}: not a release version (expected X.Y.Z, such as 0.50.0)")
    })
}

/// The release a project is on, from its toolchain pin: a version pin names it; a hex pin names it only when this
/// `wj` satisfies the pin (then it is this binary's release). Anything else needs `--from`.
pub fn release_of_pin(path: &Path) -> Result<Version> {
    let start = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    let Some(p) = pin::find_pin(&start) else {
        bail!(
            "no toolchain pin (`[toolchain] wj` in wj.toml, or a pin file) governs {}: pass --from",
            path.display()
        );
    };
    let spec = p.spec.trim();
    release_of_spec(spec, &crate::toolchain::identity::current()).ok_or_else(|| {
        anyhow::anyhow!(
            "the toolchain pin `{spec}` in {} does not name a release this wj can place: pass --from",
            p.file.display()
        )
    })
}

/// The release a pin `spec` names, for the running `wj` identified by `me`: a version pin names its own release; a
/// key or commit pin names `me`'s release when `me` satisfies it, and nothing otherwise (never a guess).
fn release_of_spec(spec: &str, me: &Identity) -> Option<Version> {
    match pin::form(spec) {
        PinForm::Version => parse_version(spec),
        PinForm::Key | PinForm::KeyOrCommit => pin::satisfies(spec, me)
            .then(|| parse_version(&me.version))
            .flatten(),
    }
}

/// Whether the git work tree holding `path` has uncommitted changes; `None` when `path` is not in one.
fn dirty(path: &Path) -> Option<bool> {
    let dir = if path.is_dir() {
        path
    } else {
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
    };
    let out = crate::git::command(["status", "--porcelain"], Some(dir))
        .output()
        .ok()?;
    out.status.success().then_some(!out.stdout.is_empty())
}

/// Run `wj fix --to`.
pub fn execute(path: &Path, opts: &MigrateOptions) -> Result<MigrateSummary> {
    if !path.exists() {
        bail!("Path does not exist: {}", path.display());
    }
    let to = version_arg("--to", &opts.to)?;
    let from = match &opts.from {
        Some(f) => version_arg("--from", f)?,
        None => release_of_pin(path)?,
    };
    if from > to {
        bail!(
            "--from {} is newer than --to {}: migrations only go forward",
            show(from),
            show(to)
        );
    }
    if opts.apply && !opts.allow_dirty {
        match dirty(path) {
            Some(false) => {}
            Some(true) => bail!("the git work tree has uncommitted changes: commit or stash them, or pass --allow-dirty"),
            None => bail!("{} is not in a git work tree, so the rewrite could not be undone: pass --allow-dirty", path.display()),
        }
    }
    let releases = chain(from, to).map_err(|e| anyhow::anyhow!("{e}"))?;
    migrate(path, opts, (from, to), &releases)
}

/// Whether the migrated `file` may be written: a file, not a link, inside `root` once every link on the way is
/// followed.
fn writable(root: &Path, file: &Path) -> bool {
    let plain = fs::symlink_metadata(file).is_ok_and(|m| m.file_type().is_file());
    let inside = match (root.canonicalize(), file.canonicalize()) {
        (Ok(r), Ok(f)) => f.starts_with(r),
        _ => false,
    };
    plain && inside
}

/// Apply `releases` (rule files, oldest first) to every `.wj` file at or under `path`.
fn migrate(
    path: &Path,
    opts: &MigrateOptions,
    (from, to): (Version, Version),
    releases: &[(&str, Vec<Rule>)],
) -> Result<MigrateSummary> {
    let root = if path.is_dir() {
        path
    } else {
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
    };
    let mut summary = MigrateSummary {
        from: show(from),
        to: show(to),
        ..Default::default()
    };
    let mut files: Vec<PathBuf> = Vec::new();
    super::fix::collect(path, &mut files, false)?;
    files.sort();
    for file in &files {
        summary.files_scanned += 1;
        let source = fs::read_to_string(file)?;
        let mut text = source.clone();
        let mut fired: Vec<String> = Vec::new();
        let mut notes: Vec<NoteHit> = Vec::new();
        for (_, rules) in releases {
            let out = apply(rules, &text);
            text = out.text;
            fired.extend(out.fired);
            // a note is reported against the text it was found in: the first release that names it
            for n in out.notes {
                if !notes
                    .iter()
                    .any(|m| (m.line, m.column, &m.id) == (n.line, n.column, &n.id))
                {
                    notes.push(n);
                }
            }
        }
        for n in &notes {
            crate::nprintln!(
                "{}:{}:{}: note [{}]: {}",
                file.display(),
                n.line,
                n.column,
                n.id,
                n.message
            );
        }
        summary.notes += notes.len();
        if text == source {
            continue;
        }
        let name = file.display().to_string();
        if super::fix::parses(&name, &source) && !super::fix::parses(&name, &text) {
            crate::neprintln!(
                "warning: {name}: does not parse after the migration; left unchanged"
            );
            summary.skipped += 1;
            continue;
        }
        if !writable(root, file) {
            crate::neprintln!(
                "warning: {name}: a symbolic link or outside {}; left unchanged",
                root.display()
            );
            summary.skipped += 1;
            continue;
        }
        let mut per: BTreeMap<&str, usize> = BTreeMap::new();
        for id in &fired {
            *per.entry(id).or_default() += 1;
            *summary.by_rule.entry(id.clone()).or_default() += 1;
        }
        let detail: Vec<String> = per.iter().map(|(id, n)| format!("{id} x{n}")).collect();
        let verb = if opts.apply {
            "migrated"
        } else {
            "would migrate"
        };
        crate::nprintln!(
            "{verb} {name}: {} rewrite(s) ({})",
            fired.len(),
            detail.join(", ")
        );
        summary.files_changed += 1;
        summary.rewrites += fired.len();
        if opts.apply {
            fs::write(file, &text)?;
        }
    }
    let ran: Vec<&str> = releases.iter().map(|(v, _)| *v).collect();
    crate::nprintln!(
        "wj fix --to {} (from {}; rule files: {}): {} file(s) scanned, {} {}, {} rewrite(s), {} note(s), {} skipped",
        summary.to,
        summary.from,
        if ran.is_empty() { "none".to_string() } else { ran.join(", ") },
        summary.files_scanned,
        summary.files_changed,
        if opts.apply { "changed" } else { "would change" },
        summary.rewrites,
        summary.notes,
        summary.skipped
    );
    if !opts.apply && summary.files_changed > 0 {
        crate::nprintln!("dry run: nothing was written; pass --apply to write");
    }
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn me(version: &str, commit: &str) -> Identity {
        Identity {
            version: version.into(),
            key: None,
            commit: Some(commit.into()),
            commit_ts: None,
            dirty: false,
            profile: None,
            build_ts: None,
        }
    }

    #[test]
    fn a_version_pin_names_its_release() {
        let i = me("0.50.0", "2b6db230c4a1");
        assert_eq!(release_of_spec("0.49", &i), Some((0, 49, 0)));
        assert_eq!(release_of_spec("v0.48.2", &i), Some((0, 48, 2)));
    }

    #[test]
    fn a_commit_pin_names_this_wj_release_only_when_this_wj_satisfies_it() {
        let i = me("0.50.0", "2b6db230c4a1");
        assert_eq!(release_of_spec("2b6db23", &i), Some((0, 50, 0)));
        assert_eq!(
            release_of_spec("2b6db24", &i),
            None,
            "a commit this wj is not built from names no release"
        );
        assert_eq!(
            release_of_spec("+2b6db23", &i),
            None,
            "a key pin with no key to match names no release"
        );
    }

    #[test]
    fn a_pin_from_wj_toml_sets_from_and_a_missing_pin_is_an_error() {
        let dir = std::env::temp_dir().join(format!("wj-fix-to-pin-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join("wj.toml"), "[toolchain]\nwj = \"0.49\"\n").unwrap();
        assert_eq!(release_of_pin(&dir.join("src")).unwrap(), (0, 49, 0));
        fs::write(dir.join("wj.toml"), "[toolchain]\nwj = \"deadbeef\"\n").unwrap();
        let err = release_of_pin(&dir).unwrap_err().to_string();
        assert!(
            err.contains("`deadbeef`") && err.contains("wj.toml") && err.contains("--from"),
            "{err}"
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("wj-fix-to-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn apply_all() -> MigrateOptions {
        MigrateOptions {
            to: "0.50.0".into(),
            from: Some("0.49.0".into()),
            apply: true,
            allow_dirty: true,
        }
    }

    /// Red at 5860475: `collect` asked `is_file`/`is_dir`, which follow links, so a link in the tree to a file or a
    /// folder outside it was collected, and `execute` wrote the migrated text through it with `fs::write`.
    #[cfg(unix)]
    #[test]
    fn a_symlink_to_outside_the_root_is_never_written() {
        let dir = scratch("symlink");
        let (root, outside) = (dir.join("root"), dir.join("outside"));
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&outside).unwrap();
        let src = "fn t() {\n    assert_gte(1, 2)\n}\n";
        fs::write(outside.join("x.wj"), src).unwrap();
        fs::write(root.join("own.wj"), src).unwrap();
        std::os::unix::fs::symlink(outside.join("x.wj"), root.join("link.wj")).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("linked_dir")).unwrap();
        let summary = execute(&root, &apply_all()).unwrap();
        assert_eq!(fs::read_to_string(outside.join("x.wj")).unwrap(), src);
        assert_eq!(summary.files_scanned, 1, "links are not followed");
        assert_eq!(
            fs::read_to_string(root.join("own.wj")).unwrap(),
            "fn t() {\n    assert_ge(1, 2)\n}\n"
        );
        // named directly, a link is not followed either
        let summary = execute(&root.join("link.wj"), &apply_all()).unwrap();
        assert_eq!(summary.files_scanned, 0);
        assert_eq!(fs::read_to_string(outside.join("x.wj")).unwrap(), src);
        // and a file reached through a linked folder above it is outside the root it was named from
        assert!(!writable(&root, &root.join("linked_dir").join("x.wj")));
        assert!(writable(&root, &root.join("own.wj")));
        fs::remove_dir_all(&dir).unwrap();
    }

    /// Red when the "does not parse after the migration" skip is deleted: a rule whose rewrite breaks the file would
    /// be written.
    #[test]
    fn a_file_that_would_not_parse_after_the_migration_is_left_unchanged() {
        let dir = scratch("unparsable");
        let src = "fn t() {\n    for i in (0..3).reversed() {}\n}\n";
        fs::write(dir.join("a.wj"), src).unwrap();
        let rules = crate::migrations::parse_rules(
            "t.wj",
            "pub const RULES: Vec<Rule> = [\nMethod { id: \"broken\", receiver: \"range\", from: \"reversed\", to: \"rev(\" },\n]\n",
        )
        .unwrap();
        let summary = migrate(
            &dir,
            &apply_all(),
            ((0, 49, 0), (0, 50, 0)),
            &[("t", rules)],
        )
        .unwrap();
        assert_eq!(summary.skipped, 1);
        assert_eq!(summary.files_changed, 0);
        assert_eq!(fs::read_to_string(dir.join("a.wj")).unwrap(), src);
        fs::remove_dir_all(&dir).unwrap();
    }
}
