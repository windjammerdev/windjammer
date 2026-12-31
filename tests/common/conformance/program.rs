//! Corpus program model: header parsing and seed templating.

use std::path::{Path, PathBuf};

pub const SEED_PLACEHOLDER: &str = "__SEED__";

#[derive(Debug, Clone)]
pub struct Program {
    pub name: String,
    pub path: PathBuf,
    pub template: String,
    pub seeds: Vec<u64>,
    pub known_expect: Vec<String>,
    pub expect_exit: i32,
    pub has_ref: bool,
    pub seeded: bool,
    pub stderr: StderrExpect,
    /// `// allow: EFFECT=RESOURCE`: grants for the interpreter, which refuses an effect nobody granted. The compiled
    /// backends have no such gate, so a program that touches a file or starts a process has to say so.
    pub allow: Vec<String>,
    /// `// reference: interpreter`: no independent oracle covers this program; the interpreter's output is its only
    /// expectation. A program says so in words, so a forgotten `// expect:` block is an error and not a weaker check.
    pub interpreter_only: bool,
}

/// Independent expectations about the stderr stream (ADR-0014 intrinsics write to it):
/// `// stderr: line` (exact lines, in order), `// stderr-has: text` (substring), `// stderr-empty`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StderrExpect {
    pub exact: Vec<String>,
    pub has: Vec<String>,
    pub empty: bool,
}

impl StderrExpect {
    pub fn is_set(&self) -> bool {
        self.empty || !self.exact.is_empty() || !self.has.is_empty()
    }

    /// None when `stderr` satisfies every expectation.
    pub fn check(&self, stderr: &str) -> Option<String> {
        if self.empty && !stderr.trim().is_empty() {
            return Some(format!("expected empty stderr, got {:?}", stderr.trim()));
        }
        if !self.exact.is_empty() {
            let got: Vec<&str> = stderr.lines().map(|l| l.trim_end()).collect();
            if got != self.exact.iter().map(|s| s.as_str()).collect::<Vec<_>>() {
                return Some(format!("stderr lines {:?} != expected {:?}", got, self.exact));
            }
        }
        for h in &self.has {
            if !stderr.contains(h.as_str()) {
                return Some(format!("stderr lacks {h:?}; got {:?}", stderr.trim()));
            }
        }
        None
    }
}

pub fn parse_stderr_header(template: &str) -> StderrExpect {
    let mut e = StderrExpect::default();
    for line in template.lines() {
        let Some(rest) = line.strip_prefix("// ") else { continue };
        let value = |v: &str| v.strip_prefix(' ').unwrap_or(v).to_string();
        if let Some(v) = rest.strip_prefix("stderr-has:") {
            e.has.push(value(v));
        } else if let Some(v) = rest.strip_prefix("stderr:") {
            e.exact.push(value(v));
        } else if rest.trim_end() == "stderr-empty" {
            e.empty = true;
        }
    }
    e
}

pub fn parse_header(template: &str) -> (Vec<u64>, Vec<String>, i32) {
    let mut seeds = Vec::new();
    let mut expect = Vec::new();
    let mut exit = 0;
    for line in template.lines() {
        let Some(rest) = line.strip_prefix("// ") else { continue };
        if let Some(v) = rest.strip_prefix("seeds:") {
            seeds = v.split_whitespace().filter_map(|s| s.parse().ok()).collect();
        } else if let Some(v) = rest.strip_prefix("expect:") {
            expect.push(v.strip_prefix(' ').unwrap_or(v).to_string());
        } else if let Some(v) = rest.strip_prefix("exit:") {
            exit = v.trim().parse().unwrap_or(0);
        }
    }
    (seeds, expect, exit)
}

pub fn parse_allow_header(template: &str) -> Vec<String> {
    template
        .lines()
        .filter_map(|l| l.strip_prefix("// allow:"))
        .map(|v| v.trim().to_string())
        .collect()
}

/// Whether the header says `// reference: interpreter`; any other value is a mistake, never ignored.
pub fn parse_reference_header(template: &str) -> Result<bool, String> {
    let mut found = false;
    for value in template
        .lines()
        .filter_map(|l| l.strip_prefix("// reference:"))
    {
        if value.trim() != "interpreter" {
            return Err(format!(
                "`// reference:{value}`: the only reference a program can name is `interpreter`"
            ));
        }
        found = true;
    }
    Ok(found)
}

pub fn load(path: &Path) -> Program {
    let template = std::fs::read_to_string(path).expect("read program");
    let (mut seeds, known_expect, expect_exit) = parse_header(&template);
    let seeded = template.contains(SEED_PLACEHOLDER);
    if seeds.is_empty() {
        seeds = if seeded { vec![1, 2, 3, 4, 5] } else { vec![0] };
    }
    let name = path.file_stem().unwrap().to_string_lossy().to_string();
    let has_ref = path.with_extension("ref.py").exists();
    let stderr = parse_stderr_header(&template);
    let allow = parse_allow_header(&template);
    let interpreter_only =
        parse_reference_header(&template).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    Program {
        name,
        path: path.to_path_buf(),
        template,
        seeds,
        known_expect,
        expect_exit,
        has_ref,
        seeded,
        stderr,
        allow,
        interpreter_only,
    }
}

impl Program {
    pub fn source_for(&self, seed: u64) -> String {
        self.template.replace(SEED_PLACEHOLDER, &seed.to_string())
    }

    pub fn dir(&self) -> &Path {
        self.path.parent().unwrap()
    }
}

/// All `*.wj` corpus programs, sorted by name.
pub fn discover(dir: &Path) -> Vec<Program> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .expect("corpus dir")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().map(|e| e == "wj").unwrap_or(false))
        .collect();
    paths.sort();
    paths.iter().map(|p| load(p)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_parses_expect_seeds_exit() {
        let (s, e, x) = parse_header("// seeds: 3 4\n// expect: a b\n// expect: c\n// exit: 101\nfn main(){}");
        assert_eq!(s, vec![3, 4]);
        assert_eq!(e, vec!["a b", "c"]);
        assert_eq!(x, 101);
    }

    #[test]
    fn grants_and_the_reference_are_read_from_the_header() {
        assert_eq!(
            parse_allow_header("// allow: fs.read=/tmp/**\n// allow: process=echo\nfn main(){}"),
            vec!["fs.read=/tmp/**", "process=echo"]
        );
        assert_eq!(parse_reference_header("fn main(){}"), Ok(false));
        assert_eq!(
            parse_reference_header("// reference: interpreter\nfn main(){}"),
            Ok(true)
        );
        assert!(parse_reference_header("// reference: go\nfn main(){}")
            .unwrap_err()
            .contains("interpreter"));
    }

    #[test]
    fn stderr_header_and_check() {
        let e = parse_stderr_header("// stderr: a\n// stderr: b\n// stderr-has: zz\nfn main(){}");
        assert_eq!(e.exact, vec!["a", "b"]);
        assert!(e.check("a\nb\nzz here").is_some(), "exact lines must match exactly");
        let h = parse_stderr_header("// stderr-has: ] x = 1\n");
        assert!(h.check("[f:1:2] x = 1").is_none());
        assert!(h.check("nothing").is_some());
        assert!(parse_stderr_header("// stderr-empty\n").check("oops").is_some());
        assert!(!parse_stderr_header("fn main(){}").is_set());
    }
}
