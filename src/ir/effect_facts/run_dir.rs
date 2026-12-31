//! `wj.toml [run] working-directory`: the directory a project's relative paths mean when it runs.
//!
//! ```toml
//! [run]
//! working-directory = "launch"   # default: "manifest"
//! ```
//!
//! * `manifest` (the default): a relative path means the manifest directory, the directory the capability grant is
//!   anchored to, wherever `wj` was started. The static pass judges a relative literal against that directory, as the
//!   runtime gate does.
//! * `launch`: a relative path means the directory `wj` was started in, as the operating system reports it for the
//!   process (never the `PWD` variable, which a parent that changes directory leaves stale). For tools that take
//!   paths from the command line. The static pass cannot know that directory, so a relative literal is decided by the
//!   runtime gate, which sees the path made absolute.
//!
//! Any other value, and any other key under `[run]`, is an error: a typo must not silently change where files land.

/// Where a project's relative paths are resolved when it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WorkingDirectory {
    /// The manifest directory (the default).
    #[default]
    Manifest,
    /// The directory the process was started in.
    Launch,
}

const KEY: &str = "working-directory";

impl WorkingDirectory {
    /// A relative file path in a literal is decided at run time, not against the grant's directory.
    pub fn relative_paths_at_run_time(self) -> bool {
        self == WorkingDirectory::Launch
    }
}

/// `[run]` of a whole `wj.toml` text; the default when the table is absent.
pub fn from_manifest_text(text: &str) -> Result<WorkingDirectory, String> {
    let doc: toml::Value = toml::from_str(text).map_err(|e| format!("wj.toml: {e}"))?;
    from_doc(&doc)
}

/// `[run]` of a parsed `wj.toml`.
pub fn from_doc(doc: &toml::Value) -> Result<WorkingDirectory, String> {
    let Some(run) = doc.get("run") else {
        return Ok(WorkingDirectory::default());
    };
    let table = run.as_table().ok_or("wj.toml: [run] must be a table")?;
    let mut wd = WorkingDirectory::default();
    for (key, val) in table {
        if key != KEY {
            return Err(format!("wj.toml [run]: unknown key `{key}` (known: {KEY})"));
        }
        wd = match val.as_str() {
            Some("manifest") => WorkingDirectory::Manifest,
            Some("launch") => WorkingDirectory::Launch,
            _ => {
                return Err(format!(
                    "wj.toml [run] {KEY}: expected \"manifest\" or \"launch\", found {val}"
                ))
            }
        };
    }
    Ok(wd)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absent_means_the_manifest_directory() {
        assert_eq!(
            from_manifest_text("[package]\nname = \"p\"\n"),
            Ok(WorkingDirectory::Manifest)
        );
        assert_eq!(
            from_manifest_text("[run]\n"),
            Ok(WorkingDirectory::Manifest)
        );
    }

    #[test]
    fn both_values_are_read() {
        assert_eq!(
            from_manifest_text("[run]\nworking-directory = \"manifest\"\n"),
            Ok(WorkingDirectory::Manifest)
        );
        assert_eq!(
            from_manifest_text("[run]\nworking-directory = \"launch\"\n"),
            Ok(WorkingDirectory::Launch)
        );
    }

    #[test]
    fn a_bad_value_or_an_unknown_key_is_an_error_naming_what_is_allowed() {
        let bad = from_manifest_text("[run]\nworking-directory = \"lauch\"\n").unwrap_err();
        assert!(
            bad.contains("\"manifest\" or \"launch\"") && bad.contains("lauch"),
            "{bad}"
        );
        let not_text = from_manifest_text("[run]\nworking-directory = true\n").unwrap_err();
        assert!(
            not_text.contains("\"manifest\" or \"launch\""),
            "{not_text}"
        );
        let key = from_manifest_text("[run]\nworking_directory = \"launch\"\n").unwrap_err();
        assert!(
            key.contains("unknown key `working_directory`")
                && key.contains("known: working-directory"),
            "{key}"
        );
        let shape = from_manifest_text("run = 1\n").unwrap_err();
        assert!(shape.contains("[run] must be a table"), "{shape}");
    }
}
