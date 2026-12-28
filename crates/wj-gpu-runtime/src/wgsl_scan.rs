//! Just enough WGSL reading for `Device` to enforce the workgroup-size limits before a backend sees a pipeline:
//! the literal `@workgroup_size(x, y, z)` of one entry point. Not a WGSL parser; the backend still validates the shader.

/// Comments removed (`//` to the end of the line, `/* */` nested), so a commented-out attribute is not read.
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

/// The `@workgroup_size` of the entry point `entry`: `Ok(None)` when no function of that name carries one (the backend
/// reports that), `Err` when its arguments are not integer literals (an override constant cannot be checked here).
pub(crate) fn workgroup_size(wgsl: &str, entry: &str) -> Result<Option<(u32, u32, u32)>, String> {
    let src = strip_comments(wgsl);
    let mut rest = src.as_str();
    while let Some(at) = rest.find("@workgroup_size") {
        let after = &rest[at + "@workgroup_size".len()..];
        let open = after.trim_start();
        let Some(args_start) = open.strip_prefix('(') else {
            rest = after;
            continue;
        };
        let Some(close) = args_start.find(')') else {
            return Ok(None);
        };
        let args = &args_start[..close];
        let tail = &args_start[close + 1..];
        rest = tail;
        // The function this attribute belongs to: the first `fn` keyword after it.
        let tb = tail.as_bytes();
        let mut k = 0usize;
        let name = loop {
            let Some(p) = tail[k..].find("fn") else {
                break None;
            };
            let s = k + p;
            let e = s + 2;
            let before_ok = s == 0 || !is_ident_byte(tb[s - 1]);
            let after_ok = e < tb.len() && !is_ident_byte(tb[e]);
            if before_ok && after_ok {
                let n: String = tail[e..]
                    .trim_start()
                    .bytes()
                    .take_while(|c| is_ident_byte(*c))
                    .map(char::from)
                    .collect();
                break Some(n);
            }
            k = e;
        };
        if name.as_deref() != Some(entry) {
            continue;
        }
        let parts: Vec<&str> = args
            .split(',')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .collect();
        if parts.is_empty() || parts.len() > 3 {
            return Err(format!(
                "entry point `{}` has a malformed @workgroup_size({})",
                entry,
                args.trim()
            ));
        }
        let mut dims = [1u32; 3];
        for (i, p) in parts.iter().enumerate() {
            dims[i] = literal(p).ok_or_else(|| {
                format!(
                    "entry point `{}`: @workgroup_size argument `{}` is not an integer literal; wj_gpu checks workgroup sizes \
                     against the device limits and cannot check an override constant",
                    entry, p
                )
            })?;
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
        assert!(workgroup_size(
            "override n: u32 = 4; @compute @workgroup_size(n) fn main() {}",
            "main"
        )
        .is_err());
    }
}
