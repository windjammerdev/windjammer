//! Tests for map key, map `get` and collection key lookup queries.

use super::*;
use crate::analyzer::{FunctionSignature, OwnershipMode, SignatureRegistry};
use crate::parser::Type;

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
