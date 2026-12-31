#![cfg(any(
    not(any(
        feature = "parser_tests",
        feature = "analyzer_tests",
        feature = "codegen_tests",
        feature = "interpreter_tests",
        feature = "conformance_tests",
        feature = "integration_tests",
    )),
    feature = "integration_tests",
    feature = "codegen_tests",
))]

//! `Type::new(self.scene)` in a method that also writes a field of `self`.
//!
//! The method takes `&mut self` (SELF-MUT, docs/spec/inference.md) and the non-Copy field passed to the
//! constructor is cloned at the read, so a caller holding the value behind `&mut` (a field, a lock guard) can call
//! it. Owned `self` with a move would consume the caller's value.
//! docs/design/ownership-receiver-and-unused-formal-assessment.md (Question A) gives the same result: an undeclared
//! `self` that writes stays borrowed (SELF-GETTER).

#[path = "common/integration_test_helpers.rs"]
mod integration_test_helpers;

use integration_test_helpers::MultiFileTest;

const SRC: &str = r#"
pub struct Scene {
    pub label: string,
}

pub struct Vox {
    pub scene: Scene,
}

impl Vox {
    pub fn new(scene: Scene) -> Vox {
        Vox { scene: scene }
    }
}

pub struct Demo {
    pub scene: Scene,
    pub grid: i32,
}

impl Demo {
    pub fn initialize(self) {
        let v = Vox::new(self.scene)
        self.grid = 1
    }
}
"#;

/// The same with `&mut self` helpers called before `Vox::new(self.scene)`.
const SRC_WITH_HELPERS: &str = r#"
pub struct Scene {
    pub label: string,
}

impl Scene {
    pub fn touch(self) {
        // no-op
    }
}

pub struct Vox {
    pub scene: Scene,
}

impl Vox {
    pub fn new(scene: Scene) -> Vox {
        Vox { scene: scene }
    }
}

pub struct Demo {
    pub scene: Scene,
    pub grid: i32,
    pub ready: bool,
}

impl Demo {
    pub fn setup_materials(self) {
        self.ready = true
    }

    pub fn build_scene(self) {
        self.scene.touch()
    }

    pub fn initialize(self) {
        self.setup_materials()
        self.build_scene()
        let v = Vox::new(self.scene)
        self.grid = 1
        self.ready = true
    }
}
"#;

#[test]
fn module_file_ctor_clones_self_field_under_mut_self() {
    let mut test = MultiFileTest::new();
    test.add_file("lib.wj", SRC);
    let map = test.compile().expect("compile");
    let rs = map.get("lib.rs").expect("lib.rs");
    eprintln!("MultiFile lib.rs:\n{rs}");
    // SELF-GETTER (docs/design/ownership-receiver-and-unused-formal-assessment.md, Question A): `initialize` writes `self.grid` after the
    // move, so an undeclared `self` is `&mut self` and the field is copied; an owned
    // receiver would discard the write for every caller.
    assert!(
        rs.contains("pub fn initialize(&mut self)"),
        "initialize writes self.grid, so &mut self:\n{rs}"
    );
    assert!(
        rs.contains("Vox::new(self.scene.clone())"),
        "the field read under &mut self is cloned:\n{rs}"
    );
    test.cargo_check().expect("cargo-check");
}

#[test]
fn module_file_ctor_after_mut_helpers_clones_self_field_under_mut_self() {
    let mut test = MultiFileTest::new();
    test.add_file("lib.wj", SRC_WITH_HELPERS);
    let map = test.compile().expect("helpers compile");
    let rs = map.get("lib.rs").expect("lib.rs");
    eprintln!("helpers MultiFile lib.rs:\n{rs}");
    // SELF-GETTER (docs/design/ownership-receiver-and-unused-formal-assessment.md, Question A): same flip as above; the method writes
    // `self` after the move, so it is `&mut self` with a field copy.
    assert!(
        rs.contains("pub fn initialize(&mut self)"),
        "initialize writes fields, so &mut self:\n{rs}"
    );
    assert!(
        rs.contains("Vox::new(self.scene.clone())"),
        "the field read under &mut self is cloned:\n{rs}"
    );
    assert!(
        !rs.contains("pub fn initialize(mut self)") && !rs.contains("pub fn initialize(self)"),
        "initialize must not infer owned self:\n{rs}"
    );
    test.cargo_check().expect("helpers cargo-check");
}
