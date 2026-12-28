//! Identifier mangling for JavaScript.

const RESERVED: &[&str] = &[
    "break", "case", "catch", "class", "const", "continue", "debugger", "default", "delete", "do", "else", "enum", "export", "extends", "false", "finally", "for", "function", "if", "import", "in", "instanceof", "let", "new", "null", "return", "super", "switch", "this", "throw", "true", "try", "typeof", "var", "void", "while", "with", "yield", "await", "async", "static", "implements", "interface", "package", "private", "protected", "public", "arguments", "eval", "undefined", "NaN", "Infinity", "Object", "Array", "Map", "Set", "String", "Number", "BigInt", "Math", "JSON", "Symbol", "Error", "Promise", "process", "console", "require", "module", "exports", "globalThis", "of",
];

/// Member names a JavaScript object or class already has a meaning for.
const RESERVED_MEMBERS: &[&str] = &["constructor", "__proto__", "prototype"];

/// `name`, out of the way of the target's `reserved` words: one of them gets a `_`, and so does a name that is one of them
/// followed by `_`s, so two names of a program never become one (`delete` -> `delete_`, `delete_` -> `delete__`).
fn escape(name: &str, reserved: &[&str]) -> String {
    let taken = reserved.iter().any(|word| {
        name.strip_prefix(word)
            .is_some_and(|rest| rest.chars().all(|c| c == '_'))
    });
    if taken {
        format!("{name}_")
    } else {
        name.to_string()
    }
}

/// Local variable / function name.
pub fn ident(name: &str) -> String {
    let n: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '_' || c == '$' {
                c
            } else {
                '_'
            }
        })
        .collect();
    escape(&n, RESERVED)
}

/// The method `name` of a class: a class cannot declare a method under a member name JavaScript owns.
pub fn method(name: &str) -> String {
    escape(&ident(name), RESERVED_MEMBERS)
}

/// Property name for a field (`0` -> `_0`).
pub fn prop(name: &str) -> String {
    if name.chars().all(|c| c.is_ascii_digit()) {
        format!("_{name}")
    } else {
        escape(name, RESERVED_MEMBERS)
    }
}

/// The constructor's parameter for a field: a binding, so a field called `default` or `this` needs another spelling there.
pub fn ctor_param(name: &str) -> String {
    ident(&prop(name))
}

/// Class name of an enum variant.
pub fn variant_class(en: &str, var: &str) -> String {
    format!("{}${}", ident(en), var)
}

pub fn js_string(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reserved_word_and_its_neighbors_stay_different_names() {
        for (reserved, spell) in [
            (RESERVED, ident as fn(&str) -> String),
            (RESERVED_MEMBERS, prop),
            (RESERVED_MEMBERS, method),
        ] {
            for word in reserved {
                let names = [word.to_string(), format!("{word}_"), format!("{word}__")];
                let out: std::collections::BTreeSet<String> =
                    names.iter().map(|n| spell(n)).collect();
                assert_eq!(out.len(), 3, "{word}: {out:?}");
                assert!(!out.contains(*word), "{word} is emitted as it is");
            }
        }
        assert_eq!(
            (
                ident("total").as_str(),
                ident("total_").as_str(),
                prop("0").as_str()
            ),
            ("total", "total_", "_0")
        );
    }

    #[test]
    fn a_field_is_stored_under_its_own_name_and_passed_under_a_legal_one() {
        assert_eq!(
            (prop("default").as_str(), ctor_param("default").as_str()),
            ("default", "default_")
        );
        assert_eq!(
            (
                prop("constructor").as_str(),
                ctor_param("constructor").as_str()
            ),
            ("constructor_", "constructor_")
        );
    }
}
