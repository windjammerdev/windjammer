//! Shared plumbing for the agent-loop tools (`check_code`, `run_code`, `test_code`, `format_code`,
//! `docs_search`): argument validation, scratch files, path resolution inside the server's working root and
//! locating the `wj` binary.

use crate::error::{McpError, McpResult};
use crate::protocol::ToolCallResult;
use crate::tools::text_response;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub fn parse_args<T: DeserializeOwned>(arguments: Value) -> McpResult<T> {
    serde_json::from_value(arguments).map_err(|e| McpError::ValidationError {
        field: "arguments".to_string(),
        message: e.to_string(),
    })
}

pub fn json_response(v: &Value) -> ToolCallResult {
    text_response(serde_json::to_string_pretty(v).unwrap_or_default())
}

/// Where a tool reads its Windjammer source from: text sent inline, or a file or project directory
/// inside the server's working root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Inline(String),
    Path(PathBuf),
}

/// The server's working root: `WJ_MCP_ROOT` when set (`wj mcp serve --root` sets it), else the
/// current directory. Canonical, so symlinks in the root itself are resolved once.
pub fn working_root() -> McpResult<PathBuf> {
    let raw = match std::env::var_os("WJ_MCP_ROOT") {
        Some(r) if !r.is_empty() => PathBuf::from(r),
        _ => std::env::current_dir().map_err(|e| McpError::InternalError {
            message: format!("cannot read the working directory: {}", e),
        })?,
    };
    raw.canonicalize().map_err(|e| McpError::InternalError {
        message: format!("cannot resolve the working root {}: {}", raw.display(), e),
    })
}

/// The one refusal message for a path that cannot be used: missing, unreadable or outside the root.
/// It is identical in every case so the answer does not reveal whether a path outside the root exists.
fn refusal(requested: &str) -> String {
    format!("{} is not available inside the working root", requested)
}

/// Resolve `requested` (relative to `root`, or absolute) to a canonical path that must exist and
/// stay inside `root`. The path is canonicalized first (so `..` and symlinks are followed) and the
/// prefix check runs on the result.
pub fn resolve_in_root(root: &Path, requested: &str) -> McpResult<PathBuf> {
    let bad = |message: String| McpError::ValidationError {
        field: "path".to_string(),
        message,
    };
    if requested.trim().is_empty() {
        return Err(bad("path is empty".to_string()));
    }
    if requested.contains('\0') {
        return Err(bad("path contains a NUL byte".to_string()));
    }
    let root = root.canonicalize().map_err(|e| McpError::InternalError {
        message: format!("cannot resolve the working root {}: {}", root.display(), e),
    })?;
    let candidate = Path::new(requested);
    let joined = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        root.join(candidate)
    };
    let real = joined
        .canonicalize()
        .map_err(|_| bad(refusal(requested)))?;
    if !real.starts_with(&root) {
        return Err(bad(refusal(requested)));
    }
    Ok(real)
}

/// Pick the source of a request: exactly one of `code` and `path`.
pub fn resolve_source(root: &Path, code: Option<String>, path: Option<String>) -> McpResult<Source> {
    match (code, path) {
        (Some(c), None) => Ok(Source::Inline(c)),
        (None, Some(p)) => Ok(Source::Path(resolve_in_root(root, &p)?)),
        (Some(_), Some(_)) => Err(McpError::ValidationError {
            field: "arguments".to_string(),
            message: "give either `code` or `path`, not both".to_string(),
        }),
        (None, None) => Err(McpError::ValidationError {
            field: "arguments".to_string(),
            message: "give `code` (source text) or `path` (a file or project directory)".to_string(),
        }),
    }
}

/// The directory a path-based `wj` run starts in: the project directory itself, or the file's folder.
pub fn run_dir(path: &Path) -> PathBuf {
    if path.is_dir() {
        path.to_path_buf()
    } else {
        path.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."))
    }
}

/// A scratch directory removed on drop.
pub struct Scratch(pub PathBuf);

impl Scratch {
    pub fn new() -> McpResult<Scratch> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("wj-mcp-{}-{}", std::process::id(), nanos));
        std::fs::create_dir_all(&dir).map_err(|e| McpError::InternalError {
            message: format!("cannot create scratch dir: {}", e),
        })?;
        Ok(Scratch(dir))
    }

    pub fn write(&self, name: &str, code: &str) -> McpResult<PathBuf> {
        let p = self.0.join(name);
        std::fs::write(&p, code).map_err(|e| McpError::InternalError {
            message: format!("cannot write {}: {}", p.display(), e),
        })?;
        Ok(p)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `WJ_BIN`, else a `wj` next to this executable, else `wj` on `PATH`.
pub fn wj_binary() -> PathBuf {
    if let Ok(p) = std::env::var("WJ_BIN") {
        return PathBuf::from(p);
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let cand = dir.join("wj");
            if cand.exists() {
                return cand;
            }
        }
    }
    PathBuf::from("wj")
}

pub struct Outcome {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
}

/// Run `wj <args>` in `cwd` with a wall-clock limit; the child is killed on timeout.
pub fn run_wj(args: &[&str], file: &Path, cwd: &Path, timeout: Duration) -> McpResult<Outcome> {
    let mut child = Command::new(wj_binary())
        .args(args)
        .arg(file)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| McpError::InternalError {
            message: format!("cannot start `{}` (set WJ_BIN): {}", wj_binary().display(), e),
        })?;
    let start = Instant::now();
    let mut timed_out = false;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() > timeout => {
                let _ = child.kill();
                timed_out = true;
                break;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(_) => break,
        }
    }
    let out = child.wait_with_output().map_err(|e| McpError::InternalError {
        message: e.to_string(),
    })?;
    Ok(Outcome {
        exit_code: out.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&out.stdout).to_string(),
        stderr: String::from_utf8_lossy(&out.stderr).to_string(),
        timed_out,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root_with_file() -> (tempfile::TempDir, PathBuf) {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/main.wj"), "fn main() {}\n").unwrap();
        (t, root)
    }

    #[test]
    fn relative_and_absolute_paths_inside_the_root_resolve() {
        let (_t, root) = root_with_file();
        assert_eq!(resolve_in_root(&root, "src/main.wj").unwrap(), root.join("src/main.wj"));
        assert_eq!(resolve_in_root(&root, "src").unwrap(), root.join("src"));
        assert_eq!(resolve_in_root(&root, "src/../src/main.wj").unwrap(), root.join("src/main.wj"));
        let abs = root.join("src/main.wj");
        assert_eq!(resolve_in_root(&root, abs.to_str().unwrap()).unwrap(), abs);
    }

    #[test]
    fn dotdot_escape_is_refused() {
        let (t, root) = root_with_file();
        let sibling = t.path().parent().unwrap();
        assert!(sibling.exists());
        assert!(resolve_in_root(&root, "..").is_err());
        assert!(resolve_in_root(&root, "../").is_err());
        assert!(resolve_in_root(&root, "src/../..").is_err());
        let name = root.file_name().unwrap().to_str().unwrap().to_string();
        assert!(resolve_in_root(&root, &format!("../{}/src/main.wj", name)).is_ok(), "re-entering the root is fine");
        assert!(resolve_in_root(&root, "../definitely-not-here").is_err());
    }

    #[test]
    fn absolute_path_outside_the_root_is_refused() {
        let (_t, root) = root_with_file();
        let other = tempfile::tempdir().unwrap();
        let f = other.path().join("x.wj");
        std::fs::write(&f, "fn main() {}\n").unwrap();
        let err = resolve_in_root(&root, f.to_str().unwrap()).unwrap_err();
        assert!(err.to_string().contains("not available inside the working root"), "{}", err);
    }

    #[test]
    fn sibling_with_the_root_name_as_prefix_is_refused() {
        let t = tempfile::tempdir().unwrap();
        let base = t.path().canonicalize().unwrap();
        std::fs::create_dir_all(base.join("proj")).unwrap();
        std::fs::create_dir_all(base.join("proj-evil")).unwrap();
        std::fs::write(base.join("proj-evil/x.wj"), "").unwrap();
        assert!(resolve_in_root(&base.join("proj"), "../proj-evil/x.wj").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn symlink_file_and_dir_pointing_outside_are_refused() {
        let (_t, root) = root_with_file();
        let other = tempfile::tempdir().unwrap();
        let secret = other.path().join("secret.wj");
        std::fs::write(&secret, "fn main() {}\n").unwrap();
        std::os::unix::fs::symlink(&secret, root.join("link.wj")).unwrap();
        std::os::unix::fs::symlink(other.path(), root.join("linkdir")).unwrap();
        assert!(resolve_in_root(&root, "link.wj").is_err());
        assert!(resolve_in_root(&root, "linkdir").is_err());
        assert!(resolve_in_root(&root, "linkdir/secret.wj").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn symlink_staying_inside_the_root_is_allowed() {
        let (_t, root) = root_with_file();
        std::os::unix::fs::symlink(root.join("src/main.wj"), root.join("alias.wj")).unwrap();
        assert_eq!(resolve_in_root(&root, "alias.wj").unwrap(), root.join("src/main.wj"));
    }

    #[test]
    fn empty_missing_and_nul_paths_are_refused() {
        let (_t, root) = root_with_file();
        assert!(resolve_in_root(&root, "").is_err());
        assert!(resolve_in_root(&root, "  ").is_err());
        assert!(resolve_in_root(&root, "nope.wj").is_err());
        assert!(resolve_in_root(&root, "src/\0main.wj").is_err());
    }

    #[test]
    fn source_needs_exactly_one_of_code_and_path() {
        let (_t, root) = root_with_file();
        assert_eq!(
            resolve_source(&root, Some("x".into()), None).unwrap(),
            Source::Inline("x".into())
        );
        assert_eq!(
            resolve_source(&root, None, Some("src/main.wj".into())).unwrap(),
            Source::Path(root.join("src/main.wj"))
        );
        assert!(resolve_source(&root, Some("x".into()), Some("src/main.wj".into())).is_err());
        assert!(resolve_source(&root, None, None).is_err());
        assert!(resolve_source(&root, None, Some("../x".into())).is_err());
    }
}
