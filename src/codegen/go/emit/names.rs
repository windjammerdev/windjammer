//! Go identifier mangling.

const RESERVED: &[&str] = &[
    "break", "case", "chan", "const", "continue", "default", "defer", "else", "fallthrough", "for", "func", "go", "goto", "if", "import", "interface", "map", "package", "range", "return", "select", "struct", "switch", "type", "var",
    // predeclared identifiers that user code could shadow harmfully
    "bool", "byte", "complex64", "complex128", "error", "float32", "float64", "int", "int8", "int16", "int32", "int64", "rune", "string", "uint", "uint8", "uint16", "uint32", "uint64", "uintptr", "true", "false", "iota", "nil", "append", "cap", "clear", "close", "complex", "copy", "delete", "imag", "len", "make", "max", "min", "new", "panic", "print", "println", "real", "recover", "any", "comparable", "main", "init", "self",
    // the packages the runtime (`wj_core.go`) imports: a package-level name of the program would clash with them
    "bufio", "cmp", "fmt", "math", "bits", "os", "reflect", "slices", "sort", "strconv", "strings", "unicode", "utf8", "unsafe",
];

/// What the runtime declares at package level, apart from its `wj..` helpers (a test below reads its source): a declaration of the
/// program with the same name is another one.
const RUNTIME: &[&str] = &[
    "Char",
    "Option",
    "Ordering",
    "Result",
    "Tuple2",
    "Tuple3",
    "Tuple4",
    "Tuple5",
    "Tuple6",
    "addC",
    "bitsOf",
    "integer",
    "isSigned",
    "maxVal",
    "minVal",
    "mulC",
    "number",
    "subC",
    "widthMask",
];

/// The first letters of every name the backend makes up (`fresh`, [`ENTRY`]) and of the runtime's helpers. A name of the program that
/// starts like that is spelled `u_..`, so the two never meet.
pub const GENERATED: &str = "wj";

/// The Go name of the function the program starts at. Go's own `main` is the wrapper that runs it.
pub const ENTRY: &str = "wj_main";

/// `name` in Go, out of the way of Go's reserved words, the runtime's declarations and the backend's own names. Two names of a
/// program never become one: a name that already looks escaped is escaped again (`len` -> `len_`, `len_` -> `len__`).
pub fn ident(name: &str) -> String {
    let n: String = name.chars().map(|c| if c.is_alphanumeric() || c == '_' { c } else { '_' }).collect();
    if n == "self" {
        return "self".into();
    }
    if n.trim_start_matches("u_").starts_with(GENERATED) {
        return format!("u_{n}");
    }
    let word = n.trim_end_matches('_');
    if RESERVED.contains(&word) || RUNTIME.contains(&word) {
        format!("{n}_")
    } else {
        n
    }
}

/// Exported field name (tuple-like `0` -> `F0`; `x` -> `X`) so reflection-based clone/debug work.
pub fn field(name: &str) -> String {
    if name.chars().all(|c| c.is_ascii_digit()) {
        return format!("F{name}");
    }
    let mut cs = name.chars();
    match cs.next() {
        Some(f) => format!("{}{}", f.to_uppercase(), cs.as_str()),
        None => String::new(),
    }
}

pub fn variant_type(en: &str, var: &str) -> String {
    format!("{}_{}", ident(en), var)
}

pub fn go_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\x{:02x}", c as u32))
            }
            // Go refuses a byte order mark anywhere but at the start of a file
            '\u{feff}' => out.push_str("\\ufeff"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codegen::go::{RUNTIME_SOURCE, STD_SOURCE};

    /// The names a Go source file declares at package level, by `func`, `type`, `var` or `const` (one per line, no method).
    fn package_names(source: &'static str) -> impl Iterator<Item = &'static str> {
        source.lines().filter_map(|line| {
            let (_, rest) = line
                .split_once(' ')
                .filter(|(word, _)| ["func", "type", "var", "const"].contains(word))?;
            let end = rest
                .find(|c: char| !c.is_alphanumeric() && c != '_')
                .unwrap_or(rest.len());
            Some(&rest[..end]).filter(|n| !n.is_empty())
        })
    }

    /// Every package-level name of the runtime is out of a program's reach, whatever it is called.
    #[test]
    fn a_name_the_runtime_declares_is_never_a_name_of_the_program() {
        let declared: Vec<&str> = [RUNTIME_SOURCE, STD_SOURCE]
            .into_iter()
            .flat_map(package_names)
            .collect();
        for known in ["Option", "Result", "Tuple2", "wjRun", "wjClone"] {
            assert!(
                declared.contains(&known),
                "{known} is not read from the runtime's source"
            );
        }
        for name in declared {
            assert_ne!(ident(name), name, "`{name}` is declared by the runtime");
        }
    }

    #[test]
    fn different_names_stay_different() {
        for names in [
            ["len", "len_", "len__"],
            ["Option", "Option_", "Option__"],
            ["wj_main", "u_wj_main", "u_u_wj_main"],
            ["main", "main_", "main__"],
        ] {
            let out: std::collections::BTreeSet<String> = names.iter().map(|n| ident(n)).collect();
            assert_eq!(out.len(), 3, "{names:?} became {out:?}");
            assert!(!out.contains(names[0]) && !out.contains(ENTRY), "{out:?}");
        }
        assert_eq!(
            (
                ident("total").as_str(),
                ident("total_").as_str(),
                ident("u_turn").as_str()
            ),
            ("total", "total_", "u_turn")
        );
    }

    /// Every package `wj_core.go` imports is reserved: a program's `fn cmp` or `let strings` must not clash with it.
    #[test]
    fn the_runtime_imports_are_reserved() {
        let block = RUNTIME_SOURCE
            .split("import (")
            .nth(1)
            .and_then(|r| r.split(')').next())
            .expect("wj_core.go has an import block");
        for path in block.lines().map(str::trim).filter(|l| l.starts_with('"')) {
            let package = path.trim_matches('"').rsplit('/').next().unwrap();
            assert!(RESERVED.contains(&package), "`{package}` (imported by wj_core.go) is not in RESERVED");
            assert_eq!(ident(package), format!("{package}_"));
        }
    }
}
