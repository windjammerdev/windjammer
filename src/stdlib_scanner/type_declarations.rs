//! The type declarations of a scanned Rust source, one line at a time: structs, their derives and public fields, exported
//! type names and `impl` headers.

pub(super) fn parse_named_struct_start(trimmed: &str) -> Option<String> {
    let rest = trimmed.strip_prefix("pub struct ")?;
    if rest.contains('(') {
        return None;
    }
    let name = rest
        .split(|c: char| c == '<' || c == '{' || c.is_whitespace())
        .next()
        .unwrap_or("")
        .trim();
    if name.is_empty() || !name.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
        return None;
    }
    Some(name.to_string())
}

/// True when `#[derive(..., Copy, ...)]`; false when derive exists without Copy; None otherwise.
pub(super) fn parse_derive_declares_copy_and_clone(trimmed: &str) -> Option<(bool, bool)> {
    if !trimmed.starts_with("#[derive") {
        return None;
    }
    let mut has_copy = false;
    let mut has_clone = false;
    for tok in trimmed.split(|c: char| !c.is_ascii_alphanumeric()) {
        if tok == "Copy" {
            has_copy = true;
        } else if tok == "Clone" {
            has_clone = true;
        }
    }
    Some((has_copy, has_clone))
}

pub(super) fn parse_pub_struct_field(trimmed: &str) -> Option<(String, String)> {
    let rest = trimmed.strip_prefix("pub ")?;
    if rest.starts_with("fn ")
        || rest.starts_with("struct ")
        || rest.starts_with("enum ")
        || rest.starts_with("use ")
        || rest.starts_with("const ")
        || rest.starts_with("type ")
        || rest.starts_with("impl ")
        || rest.starts_with("async ")
    {
        return None;
    }
    let (name, ty) = rest.split_once(':')?;
    let name = name.trim();
    if name.is_empty()
        || !name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c == '_')
    {
        return None;
    }
    let ty = ty.trim().trim_end_matches(',').trim();
    if ty.is_empty() {
        return None;
    }
    Some((name.to_string(), ty.to_string()))
}

/// `pub struct Foo` / `pub enum Bar` / `pub use path::Baz` / `pub use path::Qux as Alias`.
pub(super) fn parse_exported_type_name(trimmed: &str) -> Option<String> {
    let ident_from = |rest: &str| {
        let name = rest
            .split(|c: char| c == '<' || c == '{' || c == '(' || c == ';' || c.is_whitespace())
            .next()
            .unwrap_or("")
            .trim();
        if name.is_empty() || !name.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
            None
        } else {
            Some(name.to_string())
        }
    };
    if let Some(rest) = trimmed.strip_prefix("pub struct ") {
        return ident_from(rest);
    }
    if let Some(rest) = trimmed.strip_prefix("pub enum ") {
        return ident_from(rest);
    }
    if let Some(rest) = trimmed.strip_prefix("pub use ") {
        let rest = rest.trim_end_matches(';').trim();
        if rest.contains('{') || rest.ends_with('*') {
            return None;
        }
        let name = if let Some((_, alias)) = rest.split_once(" as ") {
            alias.trim()
        } else {
            rest.rsplit("::").next().unwrap_or(rest).trim()
        };
        return ident_from(name);
    }
    None
}

/// `impl Connection` / `impl Connection {` / `impl<'a> Connection` → `Connection`.
pub(super) fn parse_impl_type_name(trimmed: &str) -> Option<String> {
    let rest = trimmed.strip_prefix("impl")?;
    let rest = rest.trim_start();
    // Skip lifetime/type generics on the impl itself: `impl<'a> Foo`
    let after_generics = if rest.starts_with('<') {
        let mut depth = 0;
        let mut end = None;
        for (i, c) in rest.char_indices() {
            match c {
                '<' => depth += 1,
                '>' => {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(i);
                        break;
                    }
                }
                _ => {}
            }
        }
        &rest[end? + 1..]
    } else {
        rest
    };
    let after_generics = after_generics.trim_start();
    // Skip `impl Trait for Type` — register under the concrete type after `for`.
    let type_part = if let Some(idx) = after_generics.find(" for ") {
        after_generics[idx + 5..].trim_start()
    } else {
        after_generics
    };
    let name = type_part
        .split(|c: char| c == '<' || c == '{' || c.is_whitespace())
        .next()
        .unwrap_or("")
        .trim();
    if name.is_empty() || !name.chars().next().is_some_and(|c| c.is_uppercase()) {
        return None;
    }
    Some(name.to_string())
}
