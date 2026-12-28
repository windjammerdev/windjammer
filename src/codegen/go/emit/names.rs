//! Go identifier mangling.

const RESERVED: &[&str] = &[
    "break", "case", "chan", "const", "continue", "default", "defer", "else", "fallthrough", "for", "func", "go", "goto", "if", "import", "interface", "map", "package", "range", "return", "select", "struct", "switch", "type", "var",
    // predeclared identifiers that user code could shadow harmfully
    "bool", "byte", "complex64", "complex128", "error", "float32", "float64", "int", "int8", "int16", "int32", "int64", "rune", "string", "uint", "uint8", "uint16", "uint32", "uint64", "uintptr", "true", "false", "iota", "nil", "append", "cap", "clear", "close", "complex", "copy", "delete", "imag", "len", "make", "max", "min", "new", "panic", "print", "println", "real", "recover", "any", "comparable", "main", "init", "self",
    // the packages the runtime (`wj_core.go`) imports: a package-level name of the program would clash with them
    "bufio", "cmp", "fmt", "math", "bits", "os", "reflect", "slices", "sort", "strconv", "strings", "unicode", "utf8", "unsafe",
];

/// The types the runtime declares under a name that a program can write: a program's own `enum Result` is another type.
const RUNTIME_TYPES: &[&str] = &[
    "Char", "Option", "Ordering", "Result", "Tuple2", "Tuple3", "Tuple4", "Tuple5", "Tuple6",
];

pub fn ident(name: &str) -> String {
    let n: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if RUNTIME_TYPES.contains(&n.as_str()) {
        return format!("{n}_");
    }
    if n == "self" {
        return "self".into();
    }
    if RESERVED.contains(&n.as_str()) {
        if n == "main" { "wj_main".to_string() } else { format!("{n}_") }
    } else if n.starts_with("wj") {
        format!("u_{n}")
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
            c if (c as u32) < 0x20 || c as u32 == 0x7f => out.push_str(&format!("\\x{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every package `wj_core.go` imports is reserved: a program's `fn cmp` or `let strings` must not clash with it.
    #[test]
    fn the_runtime_imports_are_reserved() {
        let src = crate::codegen::go::RUNTIME_SOURCE;
        let block = src.split("import (").nth(1).and_then(|r| r.split(')').next()).expect("wj_core.go has an import block");
        for path in block.lines().map(str::trim).filter(|l| l.starts_with('"')) {
            let package = path.trim_matches('"').rsplit('/').next().unwrap();
            assert!(RESERVED.contains(&package), "`{package}` (imported by wj_core.go) is not in RESERVED");
            assert_eq!(ident(package), format!("{package}_"));
        }
    }

    /// Every type the runtime declares under a name a program can write is listed: an `enum Result` of its own must not clash with it.
    #[test]
    fn the_runtime_types_are_listed() {
        let sources = [
            crate::codegen::go::RUNTIME_SOURCE,
            crate::codegen::go::STD_SOURCE,
        ];
        let lines = sources.iter().flat_map(|s| s.lines());
        let names: Vec<&str> = lines
            .filter_map(|l| l.strip_prefix("type "))
            .map(|l| l.split(|c: char| !c.is_alphanumeric()).next().unwrap())
            .filter(|n| n.starts_with(char::is_uppercase))
            .collect();
        for name in &names {
            assert!(
                RUNTIME_TYPES.contains(name),
                "`{name}` (declared by the Go runtime) is not in RUNTIME_TYPES"
            );
            assert_eq!(ident(name), format!("{name}_"));
        }
        assert_eq!(names.len(), RUNTIME_TYPES.len());
    }
}
