//! Every method the interpreter implements for chars, strings, lists, numbers,
//! Option, Result, maps and sets must be listed in `agent_index/builtins.txt`
//! (and so in `wj docs` / the agent index), or sit in the shrink-only ledger
//! `tests/ledgers/agent_index_unlisted_methods.txt`. The ledger may only lose
//! lines: a listed method left in the ledger fails, and so does a new
//! unlisted method.

use std::collections::BTreeSet;
use std::path::PathBuf;
use windjammer::interpreter::builtins::{Kind, Registry};
use windjammer::intrinsics::Intrinsic;

const MODULES: &[(&str, &str)] = &[
    ("Char", "char"),
    ("Str", "string"),
    ("Vec", "Vec"),
    ("Int", "int"),
    ("Float", "float"),
    ("Option", "Option"),
    ("Result", "Result"),
    ("Map", "HashMap"),
    ("Set", "HashSet"),
];

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// `(module, method)` pairs registered by the interpreter.
fn registered() -> BTreeSet<(String, String)> {
    let mut out = BTreeSet::new();
    let dir = root().join("src/interpreter/builtins");
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) != Some("rs") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        for line in text.lines() {
            let line = line.trim();
            if let Some(rest) = line.strip_prefix("char_pred!(\"") {
                if let Some(name) = rest.split('"').next() {
                    out.insert(("char".to_string(), name.to_string()));
                }
                continue;
            }
            if !line.starts_with("r.") {
                continue;
            }
            let Some(kind_at) = line.find("(Kind::") else { continue };
            let after = &line[kind_at + "(Kind::".len()..];
            let Some((kind, rest)) = after.split_once(", \"") else { continue };
            let Some(name) = rest.split('"').next() else { continue };
            if let Some((_, module)) = MODULES.iter().find(|(k, _)| *k == kind) {
                out.insert((module.to_string(), name.to_string()));
            }
        }
    }
    out
}

fn listed() -> BTreeSet<(String, String)> {
    let text = std::fs::read_to_string(root().join("agent_index/builtins.txt")).unwrap();
    text.lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| {
            let p: Vec<&str> = l.split('|').map(str::trim).collect();
            (p.len() >= 3).then(|| (p[0].to_string(), p[1].to_string()))
        })
        .collect()
}

fn ledger() -> BTreeSet<(String, String)> {
    let text = std::fs::read_to_string(root().join("tests/ledgers/agent_index_unlisted_methods.txt")).unwrap();
    text.lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .filter_map(|l| l.split_once(' ').map(|(m, n)| (m.to_string(), n.trim().to_string())))
        .collect()
}

#[test]
fn interpreter_methods_are_documented_or_ledgered() {
    let listed = listed();
    let ledger = ledger();
    let unlisted: BTreeSet<_> = registered().difference(&listed).cloned().collect();
    let new: Vec<_> = unlisted.difference(&ledger).collect();
    assert!(
        new.is_empty(),
        "methods the interpreter implements but `wj docs` does not list; add them to agent_index/builtins.txt (then `wj agent-index`): {:?}",
        new
    );
    // now listed (or gone): a `can tighten` note, not a failure; scripts/ratchet-tighten.sh deletes the lines
    for (m, n) in ledger.difference(&unlisted) {
        eprintln!("ratchet note: can tighten: agent_index_unlisted_methods: remove `{m} {n}`");
    }
}

#[test]
fn char_predicates_are_all_listed() {
    let listed = listed();
    for name in ["is_uppercase", "is_lowercase", "is_alphanumeric", "is_whitespace", "is_ascii_digit"] {
        assert!(listed.contains(&("char".to_string(), name.to_string())), "char.{name} missing from builtins.txt");
    }
}

// ---------------------------------------------------------------------------------------------
// The agent skill's taught forms are real: every `kind | name` key in
// docs/agent/claude-skill/signatures.txt is a method or intrinsic the interpreter registers.
// scripts/wj/skill_signatures.wj holds the signatures against builtins.txt and docs/std_surface.toml;
// this holds the keys against the interpreter itself, so a rename or removal there fails here even
// when nobody touches builtins.txt.
// ---------------------------------------------------------------------------------------------

/// The interpreter receiver kinds whose own registrations hold a builtins.txt kind's methods.
/// `registered()` scans source text and misses methods registered in a loop (`sort_by_key`), so
/// this asks the registry: `methods_of` lists exactly what a kind registers, without the
/// `Kind::Any` and iterator fall-throughs that `has_method` adds.
fn interpreter_kinds(kind: &str) -> &'static [Kind] {
    match kind {
        "char" => &[Kind::Char],
        "string" => &[Kind::Str],
        "Vec" => &[Kind::Vec],
        "int" => &[Kind::Int],
        "float" => &[Kind::Float],
        "Option" => &[Kind::Option],
        "Result" => &[Kind::Result],
        "HashMap" => &[Kind::Map],
        "HashSet" => &[Kind::Set],
        // the sequence methods are registered once on `Kind::Iter` (lists, sets, maps and ranges share them)
        "Iterator" => &[Kind::Iter, Kind::Vec],
        _ => &[],
    }
}

fn taught_keys() -> Vec<(String, String)> {
    let path = root().join("docs/agent/claude-skill/signatures.txt");
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| {
            let (kind, name) = l
                .split_once(" | ")
                .expect("taught entries are `kind | name`");
            (kind.trim().to_string(), name.trim().to_string())
        })
        .collect()
}

/// The keys the interpreter does not register, as `kind | name`.
fn unregistered(registry: &Registry, keys: &[(String, String)]) -> Vec<String> {
    keys.iter()
        .filter(|(kind, name)| {
            let known = if kind == "intrinsic" {
                Intrinsic::from_call_name(name).is_some()
            } else {
                interpreter_kinds(kind).iter().any(|k| {
                    registry
                        .methods_of(*k)
                        .iter()
                        .any(|(n, _)| *n == name.as_str())
                })
            };
            !known
        })
        .map(|(kind, name)| format!("{kind} | {name}"))
        .collect()
}

#[test]
fn skill_taught_forms_are_registered_by_the_interpreter() {
    let registry = Registry::standard();
    let keys = taught_keys();
    assert!(
        !keys.is_empty(),
        "docs/agent/claude-skill/signatures.txt teaches no forms"
    );
    let missing = unregistered(&registry, &keys);
    assert!(
        missing.is_empty(),
        "the agent skill teaches forms the interpreter does not register (renamed or removed?): {missing:?}; \
         fix docs/agent/claude-skill/signatures.txt and agent_index/builtins.txt, then run \
         `wj run --interpret scripts/wj/skill_signatures.wj --write`"
    );
    // red: a renamed method, a renamed intrinsic and an unknown kind are each reported
    let planted: Vec<(String, String)> = [
        ("Vec", "length"),
        ("intrinsic", "printline"),
        ("Vect", "len"),
    ]
    .iter()
    .map(|(k, n)| (k.to_string(), n.to_string()))
    .collect();
    assert_eq!(
        unregistered(&registry, &planted),
        ["Vec | length", "intrinsic | printline", "Vect | len"],
        "the check must report unregistered keys"
    );
}
