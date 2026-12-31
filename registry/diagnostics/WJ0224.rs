CodeInfo {
    code: "WJ0224",
    title: "Dev-dependency used outside tests",
    severity: Severity::Error,
    category: Category::NameResolution,
    origin: Origin::FrontEnd,
    maturity: "high_confidence",
    rust_codes: &[],
    explanation: "A Rust crate the project declares only under `[dev-dependencies]` exists for tests alone: `wj test`, interpreted and compiled, serves its signature surface (`rust/<crate>.wji`) like a `[dependencies]` crate's, so a test helper crate can hand the test a value of the program's own crates. A run or build entry never loads it: `wj run`, `wj build` and the REPL build their crate host and their Cargo manifest without it. Inside one project the rule holds per file: a test source (`tests/*.wj`, `*_test.wj`) may name the crate, a program or library file may not, so `wj check`, `wj build` and `wj run` stop on the `use` or the call, and the interpreter's loader refuses it with the same text.",
    cause: "A program file (`src/main.wj`, a library module) imports or calls a crate that wj.toml lists only under `[dev-dependencies]`",
    fix: "Call the crate from a test (`tests/*.wj`, `*_test.wj`), or move it under [dependencies] if the shipped program needs it.",
    example_bad: "// wj.toml: [dependencies] probe = { path = \"../probe\" }; [dev-dependencies] probe_testing = { path = \"../probe_testing\" }\n// rust/probe_testing.wji: use probe::{Device}  pub fn open_fake(label: string) -> Device\nfn main() {\n    let d = probe_testing::open_fake(\"unit\")\n    println(\"${d.label()}\")\n}",
    example_good: "// wj.toml: [dependencies] probe = { path = \"../probe\" }; [dev-dependencies] probe_testing = { path = \"../probe_testing\" }\n// tests/fake_test.wj, a test source: dev-dependencies exist here\n@test\nfn test_fake_device() {\n    assert_eq(probe_testing::open_fake(\"unit\").label(), \"fake:unit\")\n}",
    // the case needs a manifest and a Rust crate (`tests/promises/check/`, `tests/dev_dependency_surfaces_test.rs`)
    front_end_checked: false,
}
