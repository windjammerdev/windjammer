//! OS-specific file operations shared by the compiler and the runtime: ONE source compiled into both
//! (`src/platform.rs` includes this file with `#[path]`, as `src/interpreter/mod.rs` does for `net_core`), so the
//! interpreter and a compiled program flush files the same way on every OS (docs/design/platform-boundary.md).
//!
//! Each OS provides a whole item with the same signature; callers never branch on the OS.

use std::path::Path;

/// Flush a file's or directory's data and metadata to the storage device (fsync). Windows opens no directory as a
/// file, so a directory is a no-op there; a file needs write access to be flushed there.
#[cfg(windows)]
pub fn sync_path(p: &Path) -> std::io::Result<()> {
    if p.is_dir() {
        return Ok(());
    }
    std::fs::OpenOptions::new().write(true).open(p)?.sync_all()
}

/// Flush a file's or directory's data and metadata to the storage device (fsync); a directory opens read-only.
#[cfg(not(windows))]
pub fn sync_path(p: &Path) -> std::io::Result<()> {
    std::fs::File::open(p)?.sync_all()
}

/// Whether a program name contains a path separator (`./tool`, `sub/tool`), so it names a file instead of a PATH lookup.
/// `/` separates on every OS; Windows also separates with `\`.
#[cfg(windows)]
pub fn has_path_separator(program: &str) -> bool {
    program.contains('/') || program.contains('\\')
}

/// Whether a program name contains a path separator (`./tool`, `sub/tool`), so it names a file instead of a PATH lookup.
/// `/` is the only separator off Windows (`\` is an ordinary file-name character there).
#[cfg(not(windows))]
pub fn has_path_separator(program: &str) -> bool {
    program.contains('/')
}

/// Open a portable device name the system has no file for; `None` means "open `name` as an ordinary file". Windows has no
/// `/dev`: `/dev/stdin` is a duplicate of this process's standard input handle and `/dev/null` is `NUL`. (`/dev/urandom` and
/// `/dev/random` have no file on Windows and fail to open.)
#[cfg(windows)]
pub fn open_device(name: &Path) -> Option<std::io::Result<std::fs::File>> {
    use std::os::windows::io::AsHandle;
    match name.to_str()? {
        "/dev/stdin" => Some(
            std::io::stdin()
                .as_handle()
                .try_clone_to_owned()
                .map(std::fs::File::from),
        ),
        "/dev/null" => Some(std::fs::File::open("NUL")),
        _ => None,
    }
}

/// Open a portable device name the system has no file for: none here, the device names are files.
#[cfg(not(windows))]
pub fn open_device(_name: &Path) -> Option<std::io::Result<std::fs::File>> {
    None
}

/// True when two environment variable names are the same variable: case-insensitive on Windows.
#[cfg(windows)]
pub fn env_names_equal(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// True when two environment variable names are the same variable: exact match.
#[cfg(not(windows))]
pub fn env_names_equal(a: &str, b: &str) -> bool {
    a == b
}

#[cfg(test)]
mod separator_tests {
    use super::has_path_separator;

    #[test]
    fn a_slash_is_a_separator_on_every_os() {
        assert!(has_path_separator("./tool"));
        assert!(has_path_separator("sub/tool"));
        assert!(!has_path_separator("tool"));
    }

    #[test]
    fn a_backslash_separates_only_on_windows() {
        assert_eq!(has_path_separator(".\\tool"), cfg!(windows));
    }
}
