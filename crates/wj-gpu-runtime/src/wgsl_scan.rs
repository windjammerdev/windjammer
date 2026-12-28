//! Just enough WGSL reading for `Device` to enforce the workgroup-size limits before a backend sees a pipeline: the
//! `@workgroup_size(x, y, z)` attribute of one entry point, its arguments integer literals or module-scope `const`s
//! with literal values. Not a WGSL parser; the backend still validates the shader.

/// Comments removed (`//` to the end of the line, `/* */` nested), so a commented-out attribute is not read. A block
/// comment becomes one space: in WGSL a comment separates tokens like whitespace does.
fn strip_comments(src: &str) -> String {
    let b = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let (mut i, mut depth) = (0usize, 0u32);
    let mut start = 0usize;
    while i < b.len() {
        if depth == 0 && b[i..].starts_with(b"//") {
            out.push_str(&src[start..i]);
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            start = i;
        } else if b[i..].starts_with(b"/*") {
            if depth == 0 {
                out.push_str(&src[start..i]);
            }
            depth += 1;
            i += 2;
        } else if depth > 0 && b[i..].starts_with(b"*/") {
            depth -= 1;
            i += 2;
            if depth == 0 {
                out.push(' ');
                start = i;
            }
        } else {
            i += 1;
        }
    }
    if depth == 0 {
        out.push_str(&src[start..]);
    }
    out
}

fn is_ident_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

/// The byte offset of the first non-whitespace character at or after `at`.
fn skip_ws(src: &str, at: usize) -> usize {
    src.len() - src[at..].trim_start().len()
}

/// The byte offset just past the identifier that starts at `at` (`at` itself when none does).
fn ident_end(src: &str, at: usize) -> usize {
    at + src.as_bytes()[at..]
        .iter()
        .take_while(|c| is_ident_byte(**c))
        .count()
}

/// The offset of the `)` that closes the `(` at `open`, if any.
fn matching_paren(src: &str, open: usize) -> Option<usize> {
    let mut depth = 0u32;
    for (i, c) in src.bytes().enumerate().skip(open) {
        match c {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

/// Split at commas outside parentheses; empty parts (a trailing comma) dropped.
fn split_args(args: &str) -> Vec<&str> {
    let (mut parts, mut depth, mut start) = (Vec::new(), 0i32, 0usize);
    for (i, c) in args.bytes().enumerate() {
        match c {
            b'(' => depth += 1,
            b')' => depth -= 1,
            b',' if depth == 0 => {
                parts.push(args[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(args[start..].trim());
    parts.retain(|p| !p.is_empty());
    parts
}

/// A WGSL integer literal (decimal or `0x` hex, optional `u` / `i` suffix).
fn literal(arg: &str) -> Option<u32> {
    let t = arg.trim();
    let t = t
        .strip_suffix('u')
        .or_else(|| t.strip_suffix('i'))
        .unwrap_or(t);
    match t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        Some(hex) => u32::from_str_radix(hex, 16).ok(),
        None => t.parse::<u32>().ok(),
    }
}

/// How a name used as a workgroup-size argument is declared at module scope.
enum Decl<'s> {
    /// `const name [: type] = expr;`, with its initializer.
    Const(&'s str),
    /// `override name ...`: its value is set when the pipeline is made, after this check.
    Override,
}

fn declaration<'s>(src: &'s str, name: &str) -> Option<Decl<'s>> {
    let b = src.as_bytes();
    for keyword in ["const", "override"] {
        for (at, _) in src.match_indices(keyword) {
            let end = at + keyword.len();
            if (at > 0 && is_ident_byte(b[at - 1])) || (end < b.len() && is_ident_byte(b[end])) {
                continue;
            }
            let n = skip_ws(src, end);
            let n_end = ident_end(src, n);
            if &src[n..n_end] != name {
                continue;
            }
            if keyword == "override" {
                return Some(Decl::Override);
            }
            let rest = &src[n_end..];
            let init = rest.find('=')?;
            let stop = rest[init..]
                .find(';')
                .map(|s| init + s)
                .unwrap_or(rest.len());
            return Some(Decl::Const(rest[init + 1..stop].trim()));
        }
    }
    None
}

/// One argument's value: an integer literal, or a module-scope `const` whose initializer is one (followed through
/// other consts, a few levels deep).
fn argument(src: &str, entry: &str, arg: &str) -> Result<u32, String> {
    let mut expr = arg;
    for _ in 0..8 {
        if let Some(v) = literal(expr) {
            return Ok(v);
        }
        match declaration(src, expr) {
            Some(Decl::Const(init)) => expr = init,
            Some(Decl::Override) => {
                return Err(format!(
                    "entry point `{}`: @workgroup_size argument `{}` is an override constant, set only when the \
                     pipeline is made; wj_gpu checks workgroup sizes against the device limits first, so use an \
                     integer literal or a const",
                    entry, arg
                ))
            }
            None => break,
        }
    }
    Err(format!(
        "entry point `{}`: @workgroup_size argument `{}` is neither an integer literal nor a module-scope const with a \
         literal value; wj_gpu checks workgroup sizes against the device limits and cannot evaluate it",
        entry, arg
    ))
}

/// The name of the function an attribute belongs to: the first `fn` keyword after it.
fn function_after(tail: &str) -> Option<&str> {
    let tb = tail.as_bytes();
    let mut k = 0usize;
    loop {
        let s = k + tail[k..].find("fn")?;
        let e = s + 2;
        let before_ok = s == 0 || !is_ident_byte(tb[s - 1]);
        let after_ok = e < tb.len() && !is_ident_byte(tb[e]);
        if before_ok && after_ok {
            let n = skip_ws(tail, e);
            return Some(&tail[n..ident_end(tail, n)]);
        }
        k = e;
    }
}

/// The `@workgroup_size` of the entry point `entry`: `Ok(None)` when no function of that name carries one (the backend
/// reports that), `Err` when an attribute has no closed argument list or its arguments cannot be evaluated here.
/// Whitespace and comments may stand between `@`, the attribute name and `(`, as WGSL allows.
pub(crate) fn workgroup_size(wgsl: &str, entry: &str) -> Result<Option<(u32, u32, u32)>, String> {
    let src = strip_comments(wgsl);
    let mut i = 0usize;
    while let Some(p) = src[i..].find('@') {
        let name_at = skip_ws(&src, i + p + 1);
        let name_end = ident_end(&src, name_at);
        i = name_end.max(i + p + 1);
        if &src[name_at..name_end] != "workgroup_size" {
            continue;
        }
        let open = skip_ws(&src, name_end);
        if !src[open..].starts_with('(') {
            return Err("@workgroup_size has no argument list".to_string());
        }
        let close = matching_paren(&src, open)
            .ok_or_else(|| "@workgroup_size has an unclosed `(`".to_string())?;
        let args = &src[open + 1..close];
        i = close + 1;
        if function_after(&src[i..]) != Some(entry) {
            continue;
        }
        let parts = split_args(args);
        if parts.is_empty() || parts.len() > 3 {
            return Err(format!(
                "entry point `{}` has a malformed @workgroup_size({})",
                entry,
                args.trim()
            ));
        }
        let mut dims = [1u32; 3];
        for (d, p) in parts.iter().enumerate() {
            dims[d] = argument(&src, entry, p)?;
        }
        return Ok(Some((dims[0], dims[1], dims[2])));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::workgroup_size;

    #[test]
    fn reads_the_named_entry_points_literal_size() {
        let src = "// @workgroup_size(9) fn main() {}\n@compute @workgroup_size(64) fn other() {}\n\
                   /* @workgroup_size(7) fn main */ @compute @workgroup_size(8u, 0x4, 2i)\nfn main(@builtin(global_invocation_id) g: vec3<u32>) {}";
        assert_eq!(workgroup_size(src, "main").unwrap(), Some((8, 4, 2)));
        assert_eq!(workgroup_size(src, "other").unwrap(), Some((64, 1, 1)));
        assert_eq!(workgroup_size(src, "missing").unwrap(), None);
        assert_eq!(
            workgroup_size("@compute @workgroup_size(4) fn main_x() {}", "main").unwrap(),
            None
        );
        let e = workgroup_size(
            "override n: u32 = 4; @compute @workgroup_size(n) fn main() {}",
            "main",
        )
        .unwrap_err();
        assert!(e.contains("override constant"), "{}", e);
    }

    #[test]
    fn whitespace_and_comments_inside_the_attribute_are_read() {
        for src in [
            "@compute @ workgroup_size(1024) fn main() {}",
            "@compute @/*c*/workgroup_size(1024) fn main() {}",
            "@compute @workgroup_size /* x */ (\n  1024 , // y\n) fn main() {}",
            "@compute @\n\tworkgroup_size\n(1024u,) fn main() {}",
        ] {
            assert_eq!(
                workgroup_size(src, "main").unwrap(),
                Some((1024, 1, 1)),
                "{}",
                src
            );
        }
    }

    #[test]
    fn an_unclosed_or_missing_argument_list_is_an_error() {
        for src in [
            "@compute @workgroup_size(1024 fn main() {}",
            "@compute @workgroup_size((1024) fn main() {}",
            "@compute @workgroup_size fn main() {}",
        ] {
            assert!(workgroup_size(src, "main").is_err(), "{}", src);
        }
    }

    #[test]
    fn module_consts_are_followed_and_other_names_are_errors() {
        let src =
            "const W: u32 = 0x10u;\nconst H = W;\n@compute @workgroup_size(W, H, 2) fn main() {}";
        assert_eq!(workgroup_size(src, "main").unwrap(), Some((16, 16, 2)));
        let e = workgroup_size("@compute @workgroup_size(n) fn main() {}", "main").unwrap_err();
        assert!(
            e.contains("neither an integer literal nor a module-scope const"),
            "{}",
            e
        );
        let e = workgroup_size(
            "const A = B; const B = A; @compute @workgroup_size(A) fn main() {}",
            "main",
        )
        .unwrap_err();
        assert!(e.contains("neither"), "{}", e);
    }
}
