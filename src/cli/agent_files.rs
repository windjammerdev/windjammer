//! Agent guidance shipped with every project: `AGENTS.md` and the `windjammer` skill.
//!
//! The single source is `docs/agent/` (embedded here at compile time, so an installed `wj` needs no checkout and the
//! files can never drift from the docs CI checks). `wj new` writes them into a new project; `wj agent install`
//! writes or refreshes them in an existing one.

use std::fs;
use std::path::Path;

/// `(path relative to the project root, contents)`.
pub const FILES: &[(&str, &str)] = &[
    ("AGENTS.md", include_str!("../../docs/agent/templates/AGENTS.md")),
    (".claude/skills/windjammer/SKILL.md", include_str!("../../docs/agent/claude-skill/SKILL.md")),
];

/// What `install` did with one file.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Created,
    Updated,
    Unchanged,
    /// An existing file that differs and was left alone (pass `force` to replace it).
    Kept,
}

impl Outcome {
    pub fn label(&self) -> &'static str {
        match self {
            Outcome::Created => "created",
            Outcome::Updated => "updated",
            Outcome::Unchanged => "unchanged",
            Outcome::Kept => "kept (differs from the shipped copy; use --force to replace)",
        }
    }
}

/// Write the agent files under `root`. Idempotent: a file already equal to the shipped copy is not touched.
/// The skill is ours and always refreshed; `AGENTS.md` is the project's, so an edited one is kept unless `force`.
pub fn install(root: &Path, force: bool) -> Result<Vec<(&'static str, Outcome)>, String> {
    if !root.is_dir() {
        return Err(format!("'{}' is not a directory", root.display()));
    }
    let mut out = Vec::new();
    for (rel, body) in FILES {
        let dest = root.join(rel);
        let outcome = match fs::symlink_metadata(&dest) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Outcome::Created,
            Err(e) => return Err(format!("Failed to inspect {}: {}", rel, e)),
            // Never write through a symlink (dangling or not) unless forced.
            Ok(meta) if meta.file_type().is_symlink() => {
                if force {
                    fs::remove_file(&dest).map_err(|e| format!("Failed to replace symlink {}: {}", rel, e))?;
                    Outcome::Updated
                } else {
                    Outcome::Kept
                }
            }
            Ok(_) => match fs::read(&dest) {
                Ok(cur) if cur == body.as_bytes() => Outcome::Unchanged,
                Ok(_) if *rel == "AGENTS.md" && !force => Outcome::Kept,
                Ok(_) => Outcome::Updated,
                Err(e) => return Err(format!("Failed to read {}: {}", rel, e)),
            },
        };
        if matches!(outcome, Outcome::Created | Outcome::Updated) {
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent).map_err(|e| format!("Failed to create {}: {}", parent.display(), e))?;
            }
            fs::write(&dest, body).map_err(|e| format!("Failed to write {}: {}", rel, e))?;
        }
        out.push((*rel, outcome));
    }
    Ok(out)
}

/// `wj agent install [PATH] [--force]`.
pub fn execute_install(root: &Path, force: bool) -> Result<(), String> {
    for (rel, outcome) in install(root, force)? {
        crate::nprintln!("  {}: {}", rel, outcome.label());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shipped_files_match_their_sources_in_docs_agent() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/agent");
        assert_eq!(FILES[0].1.as_bytes(), fs::read(root.join("templates/AGENTS.md")).unwrap());
        assert_eq!(FILES[1].1.as_bytes(), fs::read(root.join("claude-skill/SKILL.md")).unwrap());
    }

    #[test]
    fn written_files_equal_the_embedded_templates() {
        let d = tempfile::TempDir::new().unwrap();
        install(d.path(), false).unwrap();
        for (rel, body) in FILES {
            assert_eq!(fs::read(d.path().join(rel)).unwrap(), body.as_bytes(), "{rel}");
        }
    }

    #[test]
    fn a_non_utf8_agents_md_is_not_overwritten_without_force() {
        let d = tempfile::TempDir::new().unwrap();
        let bytes: &[u8] = &[0xff, 0xfe, b'h', b'i', 0x80];
        fs::write(d.path().join("AGENTS.md"), bytes).unwrap();
        let out = install(d.path(), false).unwrap();
        assert_eq!(out[0].1, Outcome::Kept);
        assert_eq!(fs::read(d.path().join("AGENTS.md")).unwrap(), bytes);
        let forced = install(d.path(), true).unwrap();
        assert_eq!(forced[0].1, Outcome::Updated);
        assert_eq!(fs::read(d.path().join("AGENTS.md")).unwrap(), FILES[0].1.as_bytes());
    }

    #[cfg(unix)]
    #[test]
    fn a_dangling_agents_md_symlink_is_refused_and_its_target_not_created() {
        let d = tempfile::TempDir::new().unwrap();
        let target = d.path().join("elsewhere.md");
        std::os::unix::fs::symlink(&target, d.path().join("AGENTS.md")).unwrap();
        let out = install(d.path(), false).unwrap();
        assert_eq!(out[0].1, Outcome::Kept);
        assert!(!target.exists());
        assert!(fs::symlink_metadata(d.path().join("AGENTS.md")).unwrap().file_type().is_symlink());
    }

    #[test]
    fn install_is_idempotent_and_keeps_an_edited_agents_md() {
        let d = tempfile::TempDir::new().unwrap();
        let first = install(d.path(), false).unwrap();
        assert!(first.iter().all(|(_, o)| *o == Outcome::Created));
        let second = install(d.path(), false).unwrap();
        assert!(second.iter().all(|(_, o)| *o == Outcome::Unchanged));

        fs::write(d.path().join("AGENTS.md"), "mine\n").unwrap();
        fs::write(d.path().join(".claude/skills/windjammer/SKILL.md"), "stale\n").unwrap();
        let third = install(d.path(), false).unwrap();
        assert_eq!(third[0].1, Outcome::Kept);
        assert_eq!(third[1].1, Outcome::Updated);
        assert_eq!(fs::read_to_string(d.path().join("AGENTS.md")).unwrap(), "mine\n");
        let forced = install(d.path(), true).unwrap();
        assert_eq!(forced[0].1, Outcome::Updated);
        assert_eq!(fs::read_to_string(d.path().join("AGENTS.md")).unwrap(), FILES[0].1);
    }

    #[test]
    fn install_refuses_a_missing_directory() {
        let d = tempfile::TempDir::new().unwrap();
        assert!(install(&d.path().join("nope"), false).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_path_that_cannot_be_inspected_is_reported_as_that() {
        let d = tempfile::TempDir::new().unwrap();
        let folder = Path::new(FILES[1].0).components().next().unwrap();
        // the skill's folder is a file here: the skill is neither there nor missing
        fs::write(d.path().join(folder), "").unwrap();
        let e = install(d.path(), false).unwrap_err();
        assert!(e.starts_with("Failed to inspect "), "{e}");
    }
}
