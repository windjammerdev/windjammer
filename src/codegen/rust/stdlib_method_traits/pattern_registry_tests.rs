use super::*;
use crate::analyzer::{FunctionSignature, OwnershipMode, SignatureRegistry};
use crate::parser::Expression;
use crate::parser::Type;

#[test]
fn string_find_and_chars_driven_by_stdlib_meta() {
    let reg = SignatureRegistry::new();
    assert!(
        reg.get_signature("String::find").is_some(),
        "stdlib_meta/string.wj.meta must load into SignatureRegistry"
    );
    assert!(method_arg_expects_rust_str_ref_qualified(
        "find",
        Some("String"),
        &reg,
        0
    ));
    assert!(method_returns_iterator_qualified(
        "chars",
        Some("String"),
        &reg
    ));
    assert!(method_yields_owned_iterator_elements_qualified(
        "chars",
        Some("String"),
        &reg
    ));
    assert!(method_returns_iterable_qualified("iter", Some("Vec"), &reg));
}

#[test]
fn mixed_demoted_method_later_owned_string_is_not_str_ref() {
    let sig = FunctionSignature {
        name: "App::handle".into(),
        param_types: vec![
            Type::Custom("App".into()),
            Type::Reference(Box::new(Type::Custom("str".into()))),
            Type::Reference(Box::new(Type::Custom("str".into()))),
            Type::Reference(Box::new(Type::Custom("str".into()))),
        ],
        formal_param_types: vec![
            Type::Custom("App".into()),
            Type::String,
            Type::String,
            Type::String,
        ],
        param_ownership: vec![
            OwnershipMode::Borrowed,
            OwnershipMode::Borrowed,
            OwnershipMode::Owned,
            OwnershipMode::Borrowed,
        ],
        return_type: Some(Type::String),
        return_ownership: OwnershipMode::Owned,
        has_self_receiver: true,
        is_extern: false,
        emitted_rust_ref_params: Some(vec![false, true, false, false]),
        string_ref_string_formal_params: None,
        field_extract_params: None,
        forwarding_borrow_params: None,
    };
    assert!(
        method_arg_expects_rust_str_ref_from_sig(&sig, 0),
        "demoted method slot is &str"
    );
    assert!(
        !method_arg_expects_rust_str_ref_from_sig(&sig, 2),
        "later owned String must not be Pattern/&str despite stale Reference(str)"
    );
}

#[test]
fn method_mutates_receiver_push_via_stdlib_consensus() {
    assert!(
        method_mutates_receiver("push"),
        "Vec::push / String::push are MutBorrowed in stdlib_meta"
    );
    assert!(method_mutates_receiver("insert"));
    assert!(method_mutates_receiver("clear"));
    assert!(method_mutates_receiver("take"));
}

#[test]
fn method_mutates_receiver_readonly_and_unknown_are_false() {
    assert!(!method_mutates_receiver("len"));
    assert!(!method_mutates_receiver("is_empty"));
    assert!(
        !method_mutates_receiver("totally_unknown_method_xyz"),
        "no matching signatures → conservative false"
    );
}

#[test]
fn method_mutates_receiver_replace_ambiguous_without_type() {
    // Option::replace is MutBorrowed; String::replace is Borrowed.
    assert!(
        !method_mutates_receiver("replace"),
        "unqualified consensus must not treat ambiguous replace as mutating"
    );
}

#[test]
fn method_mutates_receiver_qualified_disambiguates_replace() {
    let reg = SignatureRegistry::stdlib();
    assert!(method_mutates_receiver_qualified(
        "replace",
        Some("Option"),
        reg
    ));
    assert!(!method_mutates_receiver_qualified(
        "replace",
        Some("String"),
        reg
    ));
    assert!(method_mutates_receiver_qualified("push", Some("Vec"), reg));
    assert!(!method_mutates_receiver_qualified("len", Some("Vec"), reg));
}

#[test]
fn hashset_lookup_args_expect_borrowed_element_ref() {
    let reg = SignatureRegistry::stdlib();
    for method in ["contains", "remove"] {
        assert!(
            method_arg_expects_borrowed_reference_qualified(method, Some("HashSet"), reg, 0),
            "HashSet::{method} first arg must be &T"
        );
        assert!(
            method_arg_expects_borrowed_reference_qualified(method, Some("BTreeSet"), reg, 0),
            "BTreeSet::{method} first arg must be &T"
        );
        let sig = reg
            .get_signature(&format!("HashSet::{method}"))
            .unwrap_or_else(|| panic!("missing HashSet::{method} in stdlib_meta"));
        assert!(is_collection_key_lookup(sig, 0, Some("HashSet")));
        assert!(!method_is_index_taking_qualified(
            method,
            Some("HashSet"),
            reg
        ));
    }
}

#[test]
fn vec_remove_index_is_owned_usize_not_borrowed_key() {
    let reg = SignatureRegistry::stdlib();
    assert!(method_is_index_taking_qualified("remove", Some("Vec"), reg));
    assert!(!method_arg_expects_borrowed_reference_qualified(
        "remove",
        Some("Vec"),
        reg,
        0
    ));
    let sig = reg
        .get_signature("Vec::remove")
        .expect("Vec::remove in stdlib_meta");
    assert!(!is_collection_key_lookup(sig, 0, Some("Vec")));
    // unknown receiver must not inherit HashMap::remove Borrowed consensus.
    assert!(
        !is_collection_key_lookup(sig, 0, None),
        "Vec::remove must not be a collection-key lookup when receiver_type is None"
    );
    assert!(
        !is_collection_key_lookup(sig, 0, Some("Blackboard")),
        "Vec::remove must not be a collection-key lookup under a user impl type name"
    );
    assert!(first_arg_type(sig).is_some_and(is_usize_type));
}

#[test]
fn hashmap_get_expects_borrowed_key_ref() {
    let reg = SignatureRegistry::stdlib();
    assert!(method_arg_expects_borrowed_reference_qualified(
        "get",
        Some("HashMap"),
        reg,
        0
    ));
    assert!(method_is_map_key_qualified("get", Some("HashMap"), reg));
    assert!(method_arg_expects_borrowed_reference_qualified(
        "contains_key",
        Some("HashMap"),
        reg,
        0
    ));
    let sig = reg
        .get_signature("HashMap::get")
        .expect("HashMap::get in stdlib_meta");
    assert!(is_collection_key_lookup(sig, 0, Some("HashMap")));
    assert!(method_returns_option_shared_ref(sig));
    assert!(is_map_shared_get_call("get", Some("HashMap"), reg));
    assert!(map_has_get_mut_sibling(Some("HashMap"), reg));
    assert!(!is_map_shared_get_call("get", Some("String"), reg));
}

#[test]
fn wj_map_get_option_v_still_shared_get_via_hashmap_contract() {
    // Simulate project-analyzed std/map.wj: Map::get(key: K) -> Option<V>.
    let mut reg = SignatureRegistry::stdlib().clone();
    let mut map_get = reg
        .get_signature("HashMap::get")
        .expect("HashMap::get")
        .clone();
    map_get.name = "Map::get".to_string();
    map_get.return_type = Some(Type::Option(Box::new(Type::Custom("V".to_string()))));
    // WJ surface uses owned key; Rust backend still borrows.
    if let Some(own) = map_get.param_ownership.get_mut(1) {
        *own = OwnershipMode::Owned;
    }
    if let Some(ty) = map_get.param_types.get_mut(1) {
        *ty = Type::Custom("K".to_string());
    }
    reg.add_function("Map::get".to_string(), map_get);
    // Single-file / multipass registries often never register HashMap::get.
    reg.signatures.remove("HashMap::get");
    reg.signatures.remove("BTreeMap::get");
    assert!(
        is_map_shared_get_call("get", Some("Map"), &reg),
        "P3.638: WJ Map::get Option<V> + Owned key must still classify as shared-ref get \
         even when the project registry has no HashMap::get"
    );
    // remove returns owned Option<V> on HashMap — must not become shared-get
    assert!(!is_map_shared_get_call("remove", Some("Map"), &reg));
}

#[test]
fn mutex_lock_boundary_signature_returns_mutex_guard() {
    let reg = SignatureRegistry::stdlib();
    let sig = reg
        .get_signature("Mutex::lock")
        .expect("Mutex::lock in stdlib_meta");
    assert!(
        matches!(sig.param_ownership.first(), Some(OwnershipMode::Borrowed)),
        "Mutex::lock is &self"
    );
    assert!(
        matches!(
            sig.return_type.as_ref(),
            Some(Type::Result(ok, _))
                if matches!(
                    ok.as_ref(),
                    Type::Parameterized(n, args)
                        if n == "MutexGuard" && args.len() == 1
                )
        ),
        "Mutex::lock must return Result<MutexGuard<T>, _>, got {:?}",
        sig.return_type
    );
    assert!(reg.get_signature("RwLock::read").is_some());
    assert!(reg.get_signature("RwLock::write").is_some());
}

#[test]
fn remove_suffix_conflicts_on_first_arg_ownership() {
    let reg = SignatureRegistry::stdlib();
    assert!(
        reg.suffix_has_conflicting_first_arg_ownership("remove", 1),
        "Vec::remove(Owned) vs HashMap::remove(Borrowed) must conflict"
    );
    assert!(
        !reg.suffix_has_conflicting_first_arg_ownership("contains_key", 1),
        "map contains_key entries should agree on Borrowed key"
    );
}

#[test]
fn user_get_named_method_is_not_map_shared_get() {
    let reg = SignatureRegistry::stdlib();
    assert!(!is_map_shared_get_call("get", Some("Holder"), reg));
    assert!(!map_has_get_mut_sibling(Some("Holder"), reg));
}

#[test]
fn runtime_std_glob_imports_renamed_stem_items() {
    assert_eq!(
        format_runtime_std_use("log::*", "log_mod", None),
        "use windjammer_runtime::log_mod::*;\n"
    );
    assert_eq!(
        format_runtime_std_use("csv::*", "csv_mod", None),
        "use windjammer_runtime::csv_mod::*;\n"
    );
    assert_eq!(
        format_runtime_std_use("http::*", "http", None),
        "use windjammer_runtime::http::*;\n"
    );
    assert_eq!(
        format_runtime_std_use("log::info", "log_mod", None),
        "use windjammer_runtime::log_mod::info;\n"
    );
    let bare = format_runtime_std_use("log", "log_mod", None);
    assert!(
        bare.contains("use windjammer_runtime::log_mod as log;"),
        "bare std::log must still alias the module: {bare}"
    );
    assert!(!bare.contains("log_mod::*;"));
}

#[test]
fn runtime_borrow_is_signature_driven_not_module_name() {
    let mut sig = FunctionSignature::default();
    sig.name = "graph_circuit::exists".into();
    sig.param_types = vec![Type::String];
    sig.formal_param_types = vec![Type::String];
    sig.param_ownership = vec![OwnershipMode::Borrowed];
    // Bare WJ string + analyzer Borrowed → Rust `&str` at the call site.
    assert!(runtime_wj_owned_rust_borrowed_param(&sig, 0));
    let mut reg = SignatureRegistry::empty();
    reg.add_function(sig.name.clone(), sig.clone());
    assert!(
        runtime_std_param_needs_auto_borrow_resolved(
            &reg,
            "graph_circuit::exists",
            Some(&sig),
            0
        ),
        "Borrowed WJ-owned formal must auto-borrow even when the qualifier is not a runtime std module"
    );
    let mut owned = sig.clone();
    owned.param_ownership = vec![OwnershipMode::Owned];
    assert!(!runtime_wj_owned_rust_borrowed_param(&owned, 0));
    let mut owned_reg = SignatureRegistry::empty();
    owned_reg.add_function(owned.name.clone(), owned.clone());
    assert!(!runtime_std_param_needs_auto_borrow_resolved(
        &owned_reg,
        "graph_circuit::exists",
        Some(&owned),
        0
    ));
}

#[test]
fn mut_borrowed_vec_is_not_runtime_shared_borrow() {
    // auto_mut: `fill(self, buf: Vec<f32>)` mutates → MutBorrowed/`&mut Vec`, not AsRef/`&T`.
    let mut sig = FunctionSignature::default();
    sig.name = "Filler::fill".into();
    sig.has_self_receiver = true;
    sig.param_types = vec![
        Type::Custom("Filler".into()),
        Type::Vec(Box::new(Type::Custom("f32".into()))),
    ];
    sig.formal_param_types = vec![
        Type::Custom("Filler".into()),
        Type::Vec(Box::new(Type::Custom("f32".into()))),
    ];
    sig.param_ownership = vec![OwnershipMode::MutBorrowed, OwnershipMode::MutBorrowed];
    sig.emitted_rust_ref_params = Some(vec![false, false]);
    assert!(
        !runtime_wj_owned_rust_borrowed_param(&sig, 0),
        "MutBorrowed Vec must not force shared Ref/&buf at call sites"
    );
}

#[test]
fn bare_user_get_owned_string_beats_stdlib_get_homonym_borrow() {
    use crate::parser::Type;
    // P3.254 / wj-toml: user `get(text: string, key: string)` must move, not inherit
    // stdlib/map/json `get` borrow baseline → `get(&text, …)`.
    let mut sig = FunctionSignature::default();
    sig.name = "get".into();
    sig.param_types = vec![Type::String, Type::String];
    sig.formal_param_types = vec![Type::String, Type::String];
    sig.param_ownership = vec![OwnershipMode::Owned, OwnershipMode::Owned];
    sig.emitted_rust_ref_params = Some(vec![false, false]);
    let mut reg = SignatureRegistry::empty();
    reg.add_function(sig.name.clone(), sig.clone());
    assert!(
        !runtime_std_param_needs_auto_borrow_resolved(&reg, "get", Some(&sig), 0),
        "bare user get(text: String) must not auto-borrow via stdlib get homonym"
    );
    assert!(
        !runtime_std_param_needs_auto_borrow_resolved(&reg, "get", Some(&sig), 1),
        "bare user get key: String must not auto-borrow"
    );
}

#[test]
fn bare_user_get_with_empty_formal_param_types_still_beats_stdlib_homonym() {
    use crate::parser::Type;
    // Live same-file call sites often have `param_types` only — empty
    // `formal_param_types` must not skip the P3.254 guard (that used to treat
    // empty formals as stdlib stubs and fall through to Map/json `get` borrow).
    let mut sig = FunctionSignature::default();
    sig.name = "get".into();
    sig.param_types = vec![Type::String, Type::String];
    sig.formal_param_types = vec![];
    sig.param_ownership = vec![OwnershipMode::Owned, OwnershipMode::Owned];
    sig.emitted_rust_ref_params = None;
    let mut reg = SignatureRegistry::empty();
    reg.add_function(sig.name.clone(), sig.clone());
    assert!(
        !runtime_std_param_needs_auto_borrow_resolved(&reg, "get", Some(&sig), 0),
        "empty formal_param_types + owned param_types String must still beat stdlib get"
    );
}

#[test]
fn layered_user_get_beats_stdlib_even_when_call_site_sig_is_homonym_borrow() {
    use crate::parser::Type;
    // After prefer_global swaps the call-site sig to a borrowed stdlib/global
    // homonym, the layered registry still holds the user owned `get`.
    let mut user = FunctionSignature::default();
    user.name = "get".into();
    user.param_types = vec![Type::String, Type::String];
    user.param_ownership = vec![OwnershipMode::Owned, OwnershipMode::Owned];
    let mut stale_homonym = FunctionSignature::default();
    stale_homonym.name = "get".into();
    stale_homonym.param_types = vec![
        Type::Reference(Box::new(Type::String)),
        Type::Reference(Box::new(Type::String)),
    ];
    stale_homonym.param_ownership = vec![OwnershipMode::Borrowed, OwnershipMode::Borrowed];
    stale_homonym.emitted_rust_ref_params = Some(vec![true, true]);
    let mut reg = SignatureRegistry::empty();
    reg.add_function(user.name.clone(), user);
    assert!(
        !runtime_std_param_needs_auto_borrow_resolved(&reg, "get", Some(&stale_homonym), 0),
        "layered user owned get must beat call-site borrowed homonym + stdlib baseline"
    );
}

#[test]
fn map_key_lookup_with_non_map_receiver_type_name() {
    let reg = SignatureRegistry::stdlib();
    assert!(
        method_is_map_key_qualified("get", Some("MapCell"), reg),
        "g.data.get on MapCell must still classify as map key lookup"
    );
    assert!(
        !method_is_map_key_qualified("get", Some("NoteStore"), reg),
        "P3.581: unregistered NoteStore::get must not inherit HashMap::get `&K`"
    );
    let mut project = SignatureRegistry::empty();
    project.add_function(
        "MemoryEngine::get".to_string(),
        FunctionSignature {
            name: "MemoryEngine::get".to_string(),
            param_types: vec![Type::Custom("Key".into())],
            formal_param_types: vec![Type::Custom("Key".into())],
            param_ownership: vec![OwnershipMode::Owned],
            return_type: Some(Type::Option(Box::new(Type::Custom("Value".into())))),
            return_ownership: OwnershipMode::Owned,
            has_self_receiver: true,
            is_extern: false,
            emitted_rust_ref_params: Some(vec![false]),
            ..FunctionSignature::default()
        },
    );
    assert!(
        !method_is_map_key_qualified_with_project("get", Some("MemoryEngine"), reg, Some(&project),),
        "MemoryEngine::get(key: Key) must not inherit HashMap::get borrow homonym"
    );
    assert!(
        method_is_map_key_qualified("contains_key", Some("MutexGuard"), reg),
        "contains_key through guard wrapper must classify as map key lookup"
    );
    assert!(
        method_is_map_key_qualified("get", Some("MutexGuard"), reg),
        "get through guard wrapper must classify as map key lookup"
    );
    assert!(
        !method_is_map_key_qualified("remove", Some("Vec"), reg),
        "Vec::remove(usize) must not inherit HashMap::remove borrowed-key homonym"
    );
    assert!(
        !method_is_map_key_qualified("remove", None, reg),
        "unknown-receiver remove must not map-consensus borrow (Vec Owned vs HashMap Borrowed)"
    );
    assert!(
        method_is_map_key_qualified("remove", Some("HashMap"), reg),
        "HashMap::remove must classify as borrowed-key lookup"
    );
}

#[test]
fn debug_get_suffix_conflict() {
    let reg = SignatureRegistry::stdlib();
    crate::neprintln!(
        "conflict get={}",
        reg.suffix_has_conflicting_first_arg_ownership("get", 1)
    );
    let mut owned = vec![];
    let mut borrowed = 0usize;
    for (name, s) in reg.all_signatures() {
        if !name.ends_with("::get") && name != "get" {
            continue;
        }
        if !s.has_self_receiver {
            continue;
        }
        match s.param_ownership.get(s.arg_param_index(0)) {
            Some(OwnershipMode::Owned) => owned.push(name.clone()),
            Some(OwnershipMode::Borrowed) => borrowed += 1,
            other => crate::neprintln!("other {} {:?}", name, other),
        }
    }
    crate::neprintln!("OWNED get ({}): {:?}", owned.len(), owned);
    crate::neprintln!("BORROWED get count {}", borrowed);
}

#[test]
fn mutex_guard_get_is_collection_key_lookup_p3576() {
    let reg = SignatureRegistry::stdlib();
    let map_get = reg.get_signature("HashMap::get").expect("HashMap::get");
    assert!(
        is_collection_key_lookup(map_get, 0, Some("MutexGuard")),
        "MutexGuard + HashMap::get sig must be collection key"
    );
    assert!(
        is_collection_key_lookup(map_get, 0, Some("HashMap")),
        "HashMap::get must be collection key"
    );
    let mut bare = FunctionSignature::default();
    bare.name = "get".into();
    bare.has_self_receiver = true;
    bare.param_ownership = vec![OwnershipMode::Owned]; // stale
    bare.param_types = vec![Type::String];
    assert!(
        is_collection_key_lookup(&bare, 0, Some("MutexGuard")),
        "stale Owned get through MutexGuard must still classify via consensus"
    );
}

#[test]
fn bare_user_get_free_fn_is_not_collection_key_lookup() {
    use crate::parser::Type;
    // Phase 5 / P3.254: free-fn `get(text: string, …)` must not inherit Map::get
    // key-borrow via `is_collection_key_lookup` when receiver_type is None.
    let mut sig = FunctionSignature::default();
    sig.name = "get".into();
    sig.has_self_receiver = false;
    sig.param_types = vec![Type::String, Type::String];
    sig.param_ownership = vec![OwnershipMode::Owned, OwnershipMode::Owned];
    assert!(
        !is_collection_key_lookup(&sig, 0, None),
        "bare free-fn get must not be treated as map key lookup"
    );
    // Qualified / self methods still classify as collection keys.
    let map_get = SignatureRegistry::stdlib()
        .get_signature("HashMap::get")
        .expect("HashMap::get");
    assert!(
        is_collection_key_lookup(map_get, 0, Some("HashMap")),
        "HashMap::get remains a collection key lookup"
    );
}

#[test]
fn owned_string_emission_does_not_force_runtime_borrow() {
    use crate::parser::Type;
    let mut sig = FunctionSignature::default();
    sig.name = "build_html".into();
    sig.param_types = vec![Type::String, Type::String];
    sig.formal_param_types = vec![Type::String, Type::String];
    // Stale analyzer Borrowed must not beat codegen-owned `String` emission.
    sig.param_ownership = vec![OwnershipMode::Borrowed, OwnershipMode::Borrowed];
    sig.emitted_rust_ref_params = Some(vec![false, false]);
    let mut reg = SignatureRegistry::empty();
    reg.add_function(sig.name.clone(), sig.clone());
    assert!(
        !runtime_std_param_needs_auto_borrow_resolved(&reg, "build_html", Some(&sig), 0),
        "owned String emission must peel `&name`, not keep AsRef-style borrow"
    );
    // Owned + emitted false (escape_html after .replace) — same contract.
    let mut owned = sig.clone();
    owned.name = "escape_html".into();
    owned.param_ownership = vec![OwnershipMode::Owned, OwnershipMode::Owned];
    let mut stale = owned.clone();
    stale.param_ownership = vec![OwnershipMode::Borrowed, OwnershipMode::Borrowed];
    stale.emitted_rust_ref_params = None;
    let mut mixed = SignatureRegistry::empty();
    mixed.add_function(owned.name.clone(), stale);
    assert!(
        !runtime_std_param_needs_auto_borrow_resolved(&mixed, "escape_html", Some(&owned), 0),
        "defining-module owned emission must beat stale Borrowed registry stub"
    );
    assert!(
        crate::codegen::rust::signature_promotion::emitted_owned_arg_contract(&owned, 0),
        "Owned String + emitted false must be owned arg contract"
    );
}

#[test]
fn wj_owned_custom_stub_still_honors_json_runtime_borrow_baseline() {
    use crate::parser::Type;
    let mut stub = FunctionSignature::default();
    stub.name = "json::is_array".into();
    stub.param_types = vec![Type::Custom("Value".into())];
    stub.formal_param_types = vec![Type::Custom("Value".into())];
    stub.param_ownership = vec![OwnershipMode::Owned];
    stub.emitted_rust_ref_params = None;
    assert!(
        crate::codegen::rust::signature_promotion::emitted_owned_arg_contract(&stub, 0),
        "WJ Owned Custom stub claims owned emission (the multipass trap)"
    );
    let reg = SignatureRegistry::empty();
    assert!(
        runtime_std_param_needs_auto_borrow_resolved(&reg, "json::is_array", Some(&stub), 0),
        "stdlib runtime baseline must still auto-borrow despite WJ Owned Custom stub"
    );
    stub.emitted_rust_ref_params = Some(vec![false]);
    assert!(
        runtime_std_param_needs_auto_borrow_resolved(&reg, "json::is_array", Some(&stub), 0),
        "codegen-confirmed WJ stub owned emission must not beat runtime &Value baseline"
    );
    for key in ["json::len", "json::get", "json::get_index"] {
        let mut s = stub.clone();
        s.name = key.into();
        assert!(
            runtime_std_param_needs_auto_borrow_resolved(&reg, key, Some(&s), 0),
            "{key}: WJ Owned Custom stub must not block runtime &Value borrow"
        );
    }
}

#[test]
fn module_qualified_method_name_prefers_stdlib_key_for_lowercase_module() {
    use crate::parser::Expression;
    let json = Expression::Identifier {
        name: "json".into(),
        location: None,
    };
    assert_eq!(
        module_qualified_method_name(None, &json, "is_array", |_| false),
        "json::is_array",
        "stdlib baseline key must win even when import tracking is unavailable"
    );
    let local = Expression::Identifier {
        name: "server".into(),
        location: None,
    };
    // No stdlib `server::is_array` — stay bare (do not invent module paths).
    assert_eq!(
        module_qualified_method_name(None, &local, "is_array", |_| false),
        "is_array"
    );
}

#[test]
fn format_runtime_std_use_never_aliases_async_keyword() {
    let item = format_runtime_std_use("async_runtime::sleep_ms_blocking", "async_runtime", None);
    assert_eq!(
        item,
        "use windjammer_runtime::async_runtime::sleep_ms_blocking;\n"
    );
    let bare = format_runtime_std_use("async_runtime", "async_runtime", None);
    assert!(
        !bare.contains(" as async"),
        "must not alias async_runtime as Rust keyword async; got {bare}"
    );
    assert!(
        bare.contains("async_runtime::*"),
        "keyword stem must glob so item names stay in scope; got {bare}"
    );
}

#[test]
fn format_runtime_std_use_still_aliases_log_mod() {
    let bare = format_runtime_std_use("log", "log_mod", None);
    assert!(
        bare.contains("use windjammer_runtime::log_mod as log;"),
        "non-keyword _mod stems still alias; got {bare}"
    );
}
