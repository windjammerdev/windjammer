//! Keys name how a product was derived; a product is reused only when every input the key names is equal.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

/// A parsed file: its name and the exact text parsed (the check parses with no renames; a loader that renames would add
/// the rename map here).
///
/// A key of a later pass holds the key of every file of the program, so a key is a shared pointer and its hash is a
/// number computed once: copying or hashing one does not read the text again. Equality still compares name and text.
#[derive(Clone, Debug)]
pub struct FileKey(Arc<File>);

#[derive(Debug, PartialEq, Eq)]
struct File {
    /// The hash of `name` and `text`. First, so that files that differ are told apart before their texts are compared.
    digest: u64,
    name: String,
    text: String,
}

impl FileKey {
    pub fn new(name: &str, text: &str) -> Self {
        let mut hasher = DefaultHasher::new();
        (name, text).hash(&mut hasher);
        Self::with_digest(name, text, hasher.finish())
    }

    fn with_digest(name: &str, text: &str, digest: u64) -> Self {
        Self(Arc::new(File {
            digest,
            name: name.to_string(),
            text: text.to_string(),
        }))
    }

    pub fn name(&self) -> &str {
        &self.0.name
    }
}

impl PartialEq for FileKey {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.0 == other.0
    }
}

impl Eq for FileKey {}

impl Hash for FileKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_u64(self.0.digest);
    }
}

/// The signatures an analysis started from, named by derivation, never by content.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Globals {
    /// `SignatureRegistry::new()`.
    Stdlib,
    /// The stdlib signatures with the first-pass registry of each file merged in, in this order.
    Merged(Vec<FileKey>),
    /// The `Merged` signatures with the registries of the previous round's analyses of these files merged in: round 3
    /// starts from the second passes, and so on.
    Round(Vec<FileKey>, usize),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct AnalysisKey {
    file: FileKey,
    globals: Globals,
}

impl AnalysisKey {
    pub fn first_pass(file: &FileKey) -> Self {
        Self {
            file: file.clone(),
            globals: Globals::Stdlib,
        }
    }

    pub fn second_pass(file: &FileKey, globals: Globals) -> Self {
        Self {
            file: file.clone(),
            globals,
        }
    }

    pub fn describe(&self) -> String {
        let pass = match self.globals {
            Globals::Stdlib => "A1".to_string(),
            Globals::Merged(_) => "A2".to_string(),
            Globals::Round(_, n) => format!("A{n}"),
        };
        format!("{pass} of {}", self.file.name())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// Counts the bytes a key gives its hasher.
    #[derive(Default)]
    struct Fed(usize);

    impl Hasher for Fed {
        fn write(&mut self, bytes: &[u8]) {
            self.0 += bytes.len();
        }
        fn finish(&self) -> u64 {
            0
        }
    }

    fn fed(key: &impl Hash) -> usize {
        let mut hasher = Fed::default();
        key.hash(&mut hasher);
        hasher.0
    }

    fn program(text_len: usize) -> Vec<FileKey> {
        let text = "x".repeat(text_len);
        (0..50)
            .map(|n| FileKey::new(&format!("src/file_{n}.wj"), &text))
            .collect()
    }

    #[test]
    fn hashing_a_key_does_not_read_the_texts_of_the_program() {
        let keys = |len: usize| {
            let files = program(len);
            [
                fed(&AnalysisKey::first_pass(&files[0])),
                fed(&AnalysisKey::second_pass(
                    &files[0],
                    Globals::Merged(files.clone()),
                )),
                fed(&AnalysisKey::second_pass(
                    &files[0],
                    Globals::Round(files.clone(), 3),
                )),
            ]
        };
        assert_eq!(keys(1), keys(10_000));
    }

    #[test]
    fn copying_a_key_does_not_copy_its_text() {
        let key = FileKey::new("a.wj", "fn main() {}");
        assert!(Arc::ptr_eq(&key.0, &key.clone().0));
    }

    #[test]
    fn keys_built_apart_from_the_same_file_are_one_key() {
        let (a, b) = (
            FileKey::new("a.wj", "fn f() {}"),
            FileKey::new("a.wj", "fn f() {}"),
        );
        assert!(!Arc::ptr_eq(&a.0, &b.0));
        assert_eq!(a, b);
        assert_eq!(HashMap::from([(a, 1)]).get(&b), Some(&1));
    }

    #[test]
    fn files_whose_hashes_collide_stay_two_keys() {
        let file = |name, text| FileKey::with_digest(name, text, 7);
        let map = HashMap::from([
            (file("a.wj", "one"), 1),
            (file("a.wj", "two"), 2),
            (file("b.wj", "one"), 3),
        ]);
        assert_eq!(map.len(), 3);
        assert_eq!(map[&file("a.wj", "one")], 1);
        assert_eq!(map[&file("a.wj", "two")], 2);
        assert_eq!(map[&file("b.wj", "one")], 3);
    }

    #[test]
    fn the_same_text_and_name_split_differently_hash_differently() {
        assert_ne!(
            FileKey::new("ab", "c").0.digest,
            FileKey::new("a", "bc").0.digest
        );
    }
}
