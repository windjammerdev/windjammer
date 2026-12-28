//! A per-run working directory for interpreted programs.
//!
//! The working directory of a process is shared by every thread in it, so an interpreted program that called
//! `std::env::set_current_dir` on the host would pull the directory out from under everything else that runs in
//! the process (the test suite runs many interpreted programs beside compile jobs). `fs::set_current_dir` therefore
//! only records a directory on the `Interpreter`; relative paths of file and process builtins are resolved against
//! it, `current_dir` reports it, and a spawned process starts in it. A program that never changes directory is
//! untouched: nothing is rewritten until the first `set_current_dir`.

use super::{Interpreter, Value};
use crate::ir::effect_facts::kind::EffectKind;
use crate::ir::effect_facts::sinks::{self, Res};
use std::path::{Path, PathBuf};

/// The form a canonicalized directory is stored in as the program's directory. On Windows `canonicalize` gives
/// `\\?\C:\dir`; `fs::current_dir` would hand that back to the program and a child (cmd.exe) would start in a
/// UNC-style directory, so the verbatim prefix of a drive path is dropped (`platform::plain_path`).
pub(crate) fn stored_cwd(canonical: PathBuf) -> PathBuf {
    crate::platform::plain_path(canonical)
}

impl Interpreter {
    /// The program's working directory: the one it set, else the process's.
    pub(crate) fn current_dir_io(&self) -> std::io::Result<PathBuf> {
        match &self.virtual_cwd {
            Some(d) => Ok(d.clone()),
            None => std::env::current_dir(),
        }
    }

    /// `fs::set_current_dir`: validates like the OS would, then records the directory (the process keeps its own).
    pub(crate) fn change_dir(&mut self, to: &str) -> std::io::Result<()> {
        let target = self.resolve_in_cwd(Path::new(to));
        let canonical = std::fs::canonicalize(&target)?;
        if !canonical.is_dir() {
            return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "Not a directory (os error 20)"));
        }
        self.virtual_cwd = Some(stored_cwd(canonical));
        Ok(())
    }

    fn resolve_in_cwd(&self, p: &Path) -> PathBuf {
        match (&self.virtual_cwd, p.is_absolute()) {
            (Some(d), false) => d.join(p),
            _ => p.to_path_buf(),
        }
    }

    /// A process the program spawns starts in the program's working directory.
    pub(crate) fn start_in_cwd(&self, cmd: &mut std::process::Command) {
        if let Some(d) = &self.virtual_cwd {
            cmd.current_dir(d);
        }
    }

    /// The arguments of a file-system builtin with relative paths made absolute against the program's directory
    /// (unchanged until the program has set one).
    pub(crate) fn in_program_cwd(&self, builtin: &str, mut args: Vec<Value>) -> Vec<Value> {
        if self.virtual_cwd.is_none() {
            return args;
        }
        if !sinks::may_be_sink(builtin) {
            return args;
        }
        // the sink table says which arguments of a builtin name files; the capability gate reads the same rows
        for u in sinks::lookup(builtin).unwrap_or_default() {
            if !matches!(u.effect, EffectKind::FsRead | EffectKind::FsWrite) {
                continue;
            }
            let (i, database) = match u.res {
                Res::Arg(i) => (i, false),
                Res::Database(i) => (i, true),
                _ => continue,
            };
            if let Some(Value::Str(s)) = args.get(i) {
                let name = s.as_str();
                // a database URL names its file after a `sqlite:` scheme; a postgres URL names no local path
                if database && (name.starts_with("postgres://") || name.starts_with("postgresql://")) {
                    continue;
                }
                let (scheme, rest) = ["sqlite://", "sqlite:"]
                    .iter()
                    .filter(|_| database)
                    .find_map(|p| name.strip_prefix(p).map(|r| (*p, r)))
                    .unwrap_or(("", name));
                let (file, query) = match rest.split_once('?') {
                    Some(parts) if database => parts,
                    _ => (rest, ""),
                };
                let p = Path::new(file);
                // `:memory:` and an empty name open no file the program named: they stay as written
                if !p.is_absolute() && !file.is_empty() && file != ":memory:" {
                    let abs = self.resolve_in_cwd(p).to_string_lossy().to_string();
                    let q = if query.is_empty() {
                        String::new()
                    } else {
                        format!("?{query}")
                    };
                    args[i] = Value::str(format!("{scheme}{abs}{q}"));
                }
            }
        }
        args
    }
}

#[cfg(test)]
mod tests {
    use super::stored_cwd;
    use crate::interpreter::{Interpreter, Value};
    use crate::ir::effect_facts::kind::EffectKind;
    use crate::ir::effect_facts::sinks::{self, Res};
    use std::collections::BTreeSet;
    use std::path::PathBuf;

    /// Every file-system path argument of a sink (aliases such as `path::exists` and `db::connect` included) is rebased
    /// onto the program's working directory before the gate and the builtin see it: one base for the decision and the
    /// operation. An argument that is no path stays as written.
    #[test]
    fn every_fs_path_argument_of_a_sink_is_rebased() {
        let mut it = Interpreter::new_capturing();
        it.virtual_cwd = Some(PathBuf::from("/proj"));
        let abs = PathBuf::from("/proj")
            .join("a.txt")
            .to_string_lossy()
            .to_string();
        let mut rebased = BTreeSet::new();
        for (path, uses) in sinks::rows() {
            let names_a_file = |i: usize| {
                uses.iter().any(|u| {
                    matches!(u.effect, EffectKind::FsRead | EffectKind::FsWrite)
                        && matches!(u.res, Res::Arg(n) | Res::Database(n) if n == i)
                })
            };
            let given = (0..3).map(|_| Value::str("a.txt".to_string())).collect();
            let got = it.in_program_cwd(&format!("std::{path}"), given);
            for (i, v) in got.iter().enumerate() {
                let Value::Str(s) = v else {
                    panic!("not a string")
                };
                let want = if names_a_file(i) {
                    rebased.insert((path, i));
                    abs.as_str()
                } else {
                    "a.txt"
                };
                assert_eq!(s.as_str(), want, "{path} argument {i}");
            }
        }
        // the table itself: both paths of a copy, the directory of a command and not the command, a database
        for known in [
            ("fs::copy", 0),
            ("fs::copy", 1),
            ("fs::sync", 0),
            ("path::exists", 0),
            ("process::run_in_dir", 0),
            ("db::connect", 0),
        ] {
            assert!(rebased.contains(&known), "{known:?} is not a path argument");
        }
    }

    /// An empty database name, `sqlite:` with nothing after it and `:memory:` name no file the program chose: they stay
    /// as written. A relative file name, with or without its scheme and query, is rebased.
    #[test]
    fn database_urls_without_a_file_are_not_rebased() {
        let mut it = Interpreter::new_capturing();
        it.virtual_cwd = Some(std::path::PathBuf::from("/proj"));
        let run = |url: &str| match &it
            .in_program_cwd("db::connect", vec![Value::str(url.to_string())])[0]
        {
            Value::Str(s) => s.to_string(),
            _ => panic!("not a string"),
        };
        for same in [
            "",
            "sqlite:",
            "sqlite://",
            ":memory:",
            "sqlite::memory:",
            "postgres://h/db",
        ] {
            assert_eq!(run(same), same);
        }
        // the same join the rebase uses, so the separator is the host's
        let abs = std::path::Path::new("/proj")
            .join("app.db")
            .to_string_lossy()
            .to_string();
        assert_eq!(run("app.db"), abs);
        assert_eq!(
            run("sqlite://app.db?mode=rwc"),
            format!("sqlite://{abs}?mode=rwc")
        );
    }

    /// Every place that records the program's directory goes through `stored_cwd`; a verbatim drive path must come
    /// back plain (this fails if the function stores the canonical path as is).
    #[test]
    fn a_verbatim_drive_path_is_stored_plain() {
        assert_eq!(
            stored_cwd(PathBuf::from(r"\\?\C:\x\sub")),
            PathBuf::from(r"C:\x\sub")
        );
        assert_eq!(stored_cwd(PathBuf::from("/tmp/x")), PathBuf::from("/tmp/x"));
    }
}
