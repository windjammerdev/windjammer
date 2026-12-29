//! One Rust `pub fn` header as a [`FunctionSignature`]: name, generics and their `AsRef` / `Fn` bounds, parameter
//! ownership, parameter types and the return type.

use super::{FunctionSignature, OwnershipMode, Type};

pub(super) fn parse_function_signature(line: &str, module: &str) -> Option<FunctionSignature> {
    // most lines: reject before the allocating collapse below
    if !line.contains("pub fn ") {
        return None;
    }
    // Collapse multi-line headers (`where F: Fn(...)`) so scanners can pass
    // accumulated `pub fn … {` spans (P3.580b Server::serve).
    let line = line
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let line = line.trim();
    // Must start with "pub fn"
    if !line.starts_with("pub fn ") {
        return None;
    }

    let after_fn = line.strip_prefix("pub fn ")?;
    let (func_name, generics_str, params_str, after_params) =
        extract_rust_fn_name_generics_and_params(after_fn)?;

    // Type params bounded `S: AsRef<_>` (runtime fs/strings/db helpers) borrow at call sites.
    let asref_borrow_type_params = asref_borrow_generic_type_params(&generics_str);
    let asref_path_type_params = asref_path_type_params(&generics_str);

    // Parse parameter ownership
    let param_ownership = parse_parameters(&params_str, &asref_borrow_type_params);
    let emitted_rust_ref_params =
        parse_emitted_rust_ref_flags(&params_str, &asref_borrow_type_params);
    let mut param_types = parse_param_types(
        &params_str,
        &asref_borrow_type_params,
        &asref_path_type_params,
    );
    // `F: Fn(A) -> R` (where clause or inline generic bound) → FunctionPointer.
    apply_fn_trait_bounds_to_param_types(&mut param_types, &generics_str, &after_params);
    let has_self_receiver = first_param_is_self_receiver(&params_str);

    // Build full name with module prefix
    let full_name = format!("{}::{}", module, func_name);

    Some(FunctionSignature {
        name: full_name,
        param_types,
        formal_param_types: vec![],
        param_ownership,
        return_type: parse_return_type_after_params(&after_params),
        return_ownership: OwnershipMode::Owned, // Default
        has_self_receiver,
        is_extern: false,
        emitted_rust_ref_params,
        string_ref_string_formal_params: None,
        field_extract_params: None,
        forwarding_borrow_params: None,
    })
}

/// Rewrite bare generic params (`handler: F`) when `F: Fn(...)` / `FnMut` / `FnOnce`.
fn apply_fn_trait_bounds_to_param_types(
    param_types: &mut [Type],
    generics_str: &str,
    after_params: &str,
) {
    let mut bounds = fn_trait_bounds_from_text(generics_str);
    bounds.extend(fn_trait_bounds_from_text(after_params));
    if bounds.is_empty() {
        return;
    }
    for ty in param_types.iter_mut() {
        if let Type::Custom(name) = ty {
            if let Some(fp) = bounds.get(name.as_str()) {
                *ty = fp.clone();
            }
        }
    }
}

/// Map type-param name → `FunctionPointer` from `F: Fn(A) -> R + Send` clauses.
fn fn_trait_bounds_from_text(text: &str) -> std::collections::HashMap<String, Type> {
    let mut out = std::collections::HashMap::new();
    let mut search = text;
    while let Some(fn_at) = search.find("Fn") {
        let trait_name = if search[fn_at..].starts_with("FnOnce") {
            "FnOnce"
        } else if search[fn_at..].starts_with("FnMut") {
            "FnMut"
        } else if search[fn_at..].starts_with("Fn") {
            // Reject `FnOnce`/`FnMut` already handled; bare `Fn` must not be a prefix of a longer ident.
            let rest = &search[fn_at + 2..];
            if rest.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_') {
                search = &search[fn_at + 2..];
                continue;
            }
            "Fn"
        } else {
            search = &search[fn_at + 2..];
            continue;
        };
        let after_trait = &search[fn_at + trait_name.len()..];
        let Some(paren) = after_trait.find('(') else {
            search = &search[fn_at + trait_name.len()..];
            continue;
        };
        // Walk back from `Fn` for `ParamName: Fn(`
        let before = &search[..fn_at];
        let name_end = before.rfind(':').unwrap_or(0);
        let name_region = before[..name_end].trim_end();
        let param_name = name_region
            .rsplit(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .next()
            .unwrap_or("")
            .trim();
        if param_name.is_empty() {
            search = &search[fn_at + trait_name.len()..];
            continue;
        }
        let params_start = paren + 1;
        let Some(params_end) = matching_paren_end(after_trait, paren) else {
            search = &search[fn_at + trait_name.len()..];
            continue;
        };
        let params_inner = after_trait[params_start..params_end].trim();
        let params = if params_inner.is_empty() {
            Vec::new()
        } else {
            split_top_level_commas(params_inner)
                .into_iter()
                .map(|p| parse_owned_rust_type_name(p.trim()))
                .collect()
        };
        let after_params = after_trait[params_end + 1..].trim_start();
        let return_type = if let Some(rest) = after_params.strip_prefix("->") {
            let ret = rest
                .split('+')
                .next()
                .unwrap_or(rest)
                .split(',')
                .next()
                .unwrap_or(rest)
                .split('{')
                .next()
                .unwrap_or(rest)
                .trim();
            if ret.is_empty() || ret == "()" {
                Some(Box::new(Type::Tuple(vec![])))
            } else {
                Some(Box::new(parse_owned_rust_type_name(ret)))
            }
        } else {
            None
        };
        // FnOnce stays Custom("FnOnce") so call sites may move captures; Fn/FnMut → fn-ptr.
        let mapped = if trait_name == "FnOnce" {
            Type::Custom("FnOnce".into())
        } else {
            Type::FunctionPointer {
                params,
                return_type,
            }
        };
        out.insert(param_name.to_string(), mapped);
        search = &search[fn_at + trait_name.len()..];
    }
    out
}

fn matching_paren_end(s: &str, open_idx: usize) -> Option<usize> {
    let mut depth = 0i32;
    for (i, c) in s[open_idx..].char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(open_idx + i);
                }
            }
            _ => {}
        }
    }
    None
}

fn first_param_is_self_receiver(params_str: &str) -> bool {
    let first = params_str.split(',').next().unwrap_or("").trim();
    matches!(first, "self" | "&self" | "&mut self" | "mut self")
        || first.starts_with("self:")
        || first.starts_with("&self")
        || first.starts_with("&mut self")
        || first.starts_with("mut self:")
}

/// Strip `name<'a>` / `name<T>` generics and extract `(name, generics, params, after_params)`.
fn extract_rust_fn_name_generics_and_params(
    after_fn: &str,
) -> Option<(String, String, String, String)> {
    let name_end = after_fn.find(['<', '('])?;
    let func_name = after_fn[..name_end].trim().to_string();
    let mut rest = &after_fn[name_end..];
    let mut generics_str = String::new();
    if rest.starts_with('<') {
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
        let close = end?;
        // Keep inner generics (`S: AsRef<str>`) without the outer `<…>`.
        generics_str = rest[1..close].to_string();
        rest = &rest[close + 1..];
    }
    let open = rest.find('(')?;
    let params_start = open + 1;
    let mut depth = 0;
    let mut params_end = None;
    for (i, c) in rest[open..].char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    params_end = Some(open + i);
                    break;
                }
            }
            _ => {}
        }
    }
    let params_end = params_end?;
    Some((
        func_name,
        generics_str,
        rest[params_start..params_end].to_string(),
        rest[params_end + 1..].to_string(),
    ))
}

fn asref_target_type_name(clause_or_param: &str) -> Option<&str> {
    let start = clause_or_param.find("AsRef<")?;
    let rest = &clause_or_param[start + "AsRef<".len()..];
    let mut depth = 1i32;
    for (i, c) in rest.char_indices() {
        match c {
            '<' => depth += 1,
            '>' => {
                depth -= 1;
                if depth == 0 {
                    return Some(rest[..i].trim());
                }
            }
            _ => {}
        }
    }
    None
}

fn is_asref_path_target(target: &str) -> bool {
    target == "Path" || target.ends_with("::Path")
}

/// Type parameters with an `AsRef<_>` bound that accepts borrowed inputs at call sites.
///
/// Runtime helpers use `fn write<P: AsRef<Path>>(path: P)` / `fn len<S: AsRef<str>>(s: S)` —
/// the borrow contract is on the generic bound, not the formal (`path: P` alone looks owned).
fn asref_borrow_generic_type_params(generics_str: &str) -> Vec<String> {
    asref_borrow_bounds(generics_str)
        .into_iter()
        .map(|(name, _)| name)
        .collect()
}

/// `(type_param, AsRef target)` pairs from fn generics (`P` → `Path`, `S` → `str`).
fn asref_borrow_bounds(generics_str: &str) -> Vec<(String, String)> {
    if generics_str.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for clause in split_top_level_commas(generics_str) {
        let clause = clause.trim();
        let Some(target) = asref_target_type_name(clause) else {
            continue;
        };
        let name = clause.split([':', '+']).next().unwrap_or("").trim();
        if !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            out.push((name.to_string(), target.to_string()));
        }
    }
    out
}

fn asref_path_type_params(generics_str: &str) -> Vec<String> {
    asref_borrow_bounds(generics_str)
        .into_iter()
        .filter_map(|(name, target)| is_asref_path_target(&target).then_some(name))
        .collect()
}

fn split_top_level_commas(s: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut depth: i32 = 0;
    for (i, c) in s.char_indices() {
        match c {
            '<' | '(' | '[' => depth += 1,
            '>' | ')' | ']' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                parts.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&s[start..]);
    parts
}

fn param_type_name(param: &str) -> Option<&str> {
    let ty = param.rsplit(':').next()?.trim();
    let ty = ty.split('<').next()?.trim();
    if ty.is_empty() {
        return None;
    }
    Some(ty)
}

fn param_is_asref_borrow_type_param(param: &str, asref_borrow_type_params: &[String]) -> bool {
    param_type_name(param).is_some_and(|ty| asref_borrow_type_params.iter().any(|p| p == ty))
}

fn param_is_asref_path_type_param(param: &str, asref_path_type_params: &[String]) -> bool {
    param_type_name(param).is_some_and(|ty| asref_path_type_params.iter().any(|p| p == ty))
}

fn param_has_asref_borrow_contract(param: &str, asref_borrow_type_params: &[String]) -> bool {
    // Signature-driven: any `AsRef<_>` (Path, str, [u8], …) or generic with that bound.
    param.contains("AsRef<") || param_is_asref_borrow_type_param(param, asref_borrow_type_params)
}

fn param_has_asref_path_contract(param: &str, asref_path_type_params: &[String]) -> bool {
    asref_target_type_name(param).is_some_and(is_asref_path_target)
        || param_is_asref_path_type_param(param, asref_path_type_params)
}

fn parse_parameters(params_str: &str, asref_borrow_type_params: &[String]) -> Vec<OwnershipMode> {
    if params_str.trim().is_empty() {
        return Vec::new();
    }

    split_top_level_commas(params_str)
        .into_iter()
        .map(|param| {
            let param = param.trim();

            // Check for &mut
            if param.contains("&mut ") {
                OwnershipMode::MutBorrowed
            }
            // AsRef<_> and generic params with those bounds
            else if param_has_asref_borrow_contract(param, asref_borrow_type_params) {
                OwnershipMode::Borrowed
            }
            // Check for &
            else if param.contains('&') && !param.contains("&mut") {
                OwnershipMode::Borrowed
            }
            // Otherwise owned
            else {
                OwnershipMode::Owned
            }
        })
        .collect()
}

/// True when the scanned Rust formal lowers to shared borrow (`&str`, `&T`, `AsRef<_>`).
fn parse_emitted_rust_ref_flags(
    params_str: &str,
    asref_borrow_type_params: &[String],
) -> Option<Vec<bool>> {
    if params_str.trim().is_empty() {
        return Some(vec![]);
    }
    Some(
        split_top_level_commas(params_str)
            .into_iter()
            .map(|param| {
                let param = param.trim();
                param_has_asref_borrow_contract(param, asref_borrow_type_params)
                    || param.contains("&str")
                    || (param.contains('&') && !param.contains("&mut"))
            })
            .collect(),
    )
}

/// Best-effort Rust formal → WJ `Type` for IR/call-site coercion (signature-driven).
///
/// Maps `&str` / `AsRef<str>` to `Reference(str)`, `AsRef<Path>` to `Reference(Path)`,
/// and common owned formals (`String`, `Vec<String>`, …) to owned types.
fn parse_param_types(
    params_str: &str,
    asref_borrow_type_params: &[String],
    asref_path_type_params: &[String],
) -> Vec<Type> {
    if params_str.trim().is_empty() {
        return Vec::new();
    }
    split_top_level_commas(params_str)
        .into_iter()
        .map(|param| {
            parse_one_rust_param_type(
                param.trim(),
                asref_borrow_type_params,
                asref_path_type_params,
            )
        })
        .collect()
}

pub(super) fn parse_one_rust_param_type(
    param: &str,
    asref_borrow_type_params: &[String],
    asref_path_type_params: &[String],
) -> Type {
    let ty = param.rsplit(':').next().unwrap_or(param).trim();

    if ty == "self" || ty == "&self" || ty.starts_with("&self") {
        return Type::Reference(Box::new(Type::Custom("Self".into())));
    }
    if ty == "&mut self" || ty.starts_with("&mut self") {
        return Type::MutableReference(Box::new(Type::Custom("Self".into())));
    }
    if ty == "mut self" || ty.starts_with("mut self") {
        return Type::Custom("Self".into());
    }

    // Distinguish Path vs str AsRef so formals can demote only for Path reuse
    // (`fs::write` → `fs::read`) while `strings::` / `db::` keep owned WJ `string`.
    if param_has_asref_path_contract(param, asref_path_type_params) {
        return Type::Reference(Box::new(Type::Custom("Path".into())));
    }
    if param_has_asref_borrow_contract(param, asref_borrow_type_params)
        || ty == "&str"
        || ty.starts_with("&str")
    {
        return Type::Reference(Box::new(Type::Custom("str".into())));
    }

    if let Some(inner) = ty.strip_prefix("&mut ") {
        return Type::MutableReference(Box::new(parse_owned_rust_type_name(inner.trim())));
    }
    if let Some(inner) = ty.strip_prefix('&') {
        return Type::Reference(Box::new(parse_owned_rust_type_name(inner.trim())));
    }
    if let Some(inner) = ty.strip_prefix("impl ") {
        if param_has_asref_path_contract(inner, &[]) {
            return Type::Reference(Box::new(Type::Custom("Path".into())));
        }
        if param_has_asref_borrow_contract(inner, &[]) {
            return Type::Reference(Box::new(Type::Custom("str".into())));
        }
        return parse_owned_rust_type_name(inner.trim());
    }
    parse_owned_rust_type_name(ty)
}

/// The header declares the result `!`.
pub(super) fn is_declared_never_returning(header: &str) -> bool {
    header
        .rsplit_once("->")
        .is_some_and(|(_, result)| result.trim_start().starts_with('!'))
}

fn parse_return_type_after_params(after_params: &str) -> Option<Type> {
    let rest = after_params.trim();
    let rest = rest.strip_prefix("->")?.trim();
    let ty = rest
        .split('{')
        .next()
        .unwrap_or(rest)
        .split("where")
        .next()
        .unwrap_or(rest)
        .trim();
    if ty.is_empty() || ty == "!" {
        return None;
    }
    Some(parse_owned_rust_type_name(ty))
}

fn parse_generic_args(ty: &str) -> Option<Vec<Type>> {
    let start = ty.find('<')?;
    let inner = ty[start + 1..].strip_suffix('>')?;
    let mut args = Vec::new();
    let mut depth = 0i32;
    let mut start_arg = 0;
    for (i, c) in inner.char_indices() {
        match c {
            '<' => depth += 1,
            '>' => depth -= 1,
            ',' if depth == 0 => {
                args.push(parse_owned_rust_type_name(inner[start_arg..i].trim()));
                start_arg = i + 1;
            }
            _ => {}
        }
    }
    let last = inner[start_arg..].trim();
    if !last.is_empty() {
        args.push(parse_owned_rust_type_name(last));
    }
    Some(args)
}

fn parse_owned_rust_type_name(ty: &str) -> Type {
    let ty = ty.trim();
    if ty == "()" {
        return Type::Tuple(vec![]);
    }
    // `&[T]` arrives here as `[T]` after the shared-ref `&` strip in `parse_one_rust_param_type`.
    // Represent slices as `Vec<T>` so prefer_shared_ref / call-site borrow match WJ `Vec`.
    if let Some(inner) = ty.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        return Type::Vec(Box::new(parse_owned_rust_type_name(inner.trim())));
    }
    let base = ty.split('<').next().unwrap_or(ty).trim();
    match base {
        "String" | "str" => Type::String,
        "bool" => Type::Bool,
        "i32" | "i64" | "isize" | "u32" | "u64" | "usize" | "f32" | "f64" => {
            Type::Custom(base.to_string())
        }
        "Vec" => {
            if let Some(inner) = ty.strip_prefix("Vec<").and_then(|s| s.strip_suffix('>')) {
                Type::Vec(Box::new(parse_owned_rust_type_name(inner.trim())))
            } else {
                Type::Vec(Box::new(Type::Custom("Unknown".into())))
            }
        }
        "Result" => {
            let args = parse_generic_args(ty).unwrap_or_default();
            match args.as_slice() {
                [ok, err] => Type::Result(Box::new(ok.clone()), Box::new(err.clone())),
                [ok] => Type::Result(Box::new(ok.clone()), Box::new(Type::String)),
                _ => Type::Custom("Result".into()),
            }
        }
        _ => Type::Custom(base.to_string()),
    }
}
