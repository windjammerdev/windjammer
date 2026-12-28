//! The committed `wj_gpu` surface (`crates/wj-gpu-runtime/wj_gpu.wji`) drives the real `wj_gpu` crate from a
//! Windjammer test, interpreted (through the crate host) and compiled (`cargo test` of the generated crate).
//! Run: `cargo test --release --test wj_gpu_surface`.
//!
//! The device is the crate's own fake backend, reached through a test-only surface crate under
//! `[dev-dependencies]` (ADR-0031, "Test-only surfaces"): `wj_gpu_testing::open_fake()` returns a `wj_gpu::Device`
//! over `FakeBackend` with one registered compute program, `DoubleU32` (word i = word i * 2). The oracle is that
//! program's definition: [1, 2, 3, 4] dispatched once reads back as [2, 4, 6, 8], in both modes. The project
//! depends on `wj_gpu` with its default features (as a user's would), so each mode builds the wgpu backend once.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const WJ: &str = env!("CARGO_BIN_EXE_wj");

const TESTING_LIB: &str = r#"
use wj_gpu::{Device, FakeBackend, FakeEntry, FakeProgram};

const DOUBLE_U32: &str = "// fake: word i = word i * 2\n@compute @workgroup_size(64) fn main() {}\n";

pub fn double_u32_wgsl() -> String {
    DOUBLE_U32.to_string()
}

pub fn open_fake() -> Device {
    let fake = FakeBackend::hardware().with_shader(DOUBLE_U32, &[("main", FakeEntry::Compute(FakeProgram::DoubleU32))]);
    Device::new(Box::new(fake)).expect("the fake backend opens")
}
"#;

const TESTING_SURFACE: &str = "\
use wj_gpu::{Device}

pub fn double_u32_wgsl() -> string
pub fn open_fake() -> Device
";

const DISPATCH_TEST: &str = "\
use wj_gpu
use wj_gpu::Handle
use wj_gpu_testing

@test
fn test_dispatch_doubles_four_words_on_the_fake() {
    let mut d = wj_gpu_testing::open_fake()
    let buf = d.create_buffer(\"storage\", 16).unwrap()
    let data: Vec<u8> = [1, 0, 0, 0, 2, 0, 0, 0, 3, 0, 0, 0, 4, 0, 0, 0]
    d.write_buffer(buf, 0, &data).unwrap()
    let shader = d.create_shader(wj_gpu_testing::double_u32_wgsl()).unwrap()
    let pipeline = d.create_compute_pipeline(shader, \"main\").unwrap()
    // typed slots: a tuple literal holding a struct that is passed on types its ints as i64 in compiled builds
    let group: u32 = 0
    let binding: u32 = 0
    let binds: Vec<(u32, u32, Handle)> = [(group, binding, buf)]
    d.dispatch(pipeline, &binds, [1, 1, 1]).unwrap()
    let out = d.read_buffer(buf, 0, 16).unwrap()
    let want: Vec<u8> = [2, 0, 0, 0, 4, 0, 0, 0, 6, 0, 0, 0, 8, 0, 0, 0]
    assert_eq(out, want)
    d.release(buf).unwrap()
    assert_eq(d.live_resources(), 2)
}
";

struct Project {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    cache: PathBuf,
}

fn text(o: &Output) -> String {
    format!(
        "status {:?}\n--- stdout\n{}\n--- stderr\n{}",
        o.status.code(),
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

fn write(path: &Path, body: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
}

impl Project {
    fn new() -> Project {
        let runtime = Path::new(env!("CARGO_MANIFEST_DIR")).join("crates/wj-gpu-runtime");
        let surface = std::fs::read_to_string(runtime.join("wj_gpu.wji")).unwrap();
        let tmp = tempfile::TempDir::new().unwrap();
        let base = tmp.path();
        let dep = format!(
            "wj_gpu = {{ path = {:?} }}\n",
            runtime.display().to_string()
        );
        write(
            &base.join("wj_gpu_testing/Cargo.toml"),
            &format!("[package]\nname = \"wj_gpu_testing\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n\n[dependencies]\n{dep}"),
        );
        write(&base.join("wj_gpu_testing/src/lib.rs"), TESTING_LIB);
        let root = base.join("app");
        write(
            &root.join("wj.toml"),
            &format!(
                "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\n{dep}\n[dev-dependencies]\nwj_gpu_testing = {{ path = \"../wj_gpu_testing\" }}\n\n[capabilities]\nffi = [\"wj_gpu\", \"wj_gpu_testing\"]\n"
            ),
        );
        write(&root.join("rust/wj_gpu.wji"), &surface);
        write(&root.join("rust/wj_gpu_testing.wji"), TESTING_SURFACE);
        write(&root.join("tests/dispatch_test.wj"), DISPATCH_TEST);
        write(&root.join("src/main.wj"), "fn main() {\n}\n");
        let cache = base.join("wjcache");
        std::fs::create_dir_all(&cache).unwrap();
        Project {
            _tmp: tmp,
            root,
            cache,
        }
    }

    fn wj(&self, args: &[&str]) -> Output {
        Command::new(WJ)
            .args(args)
            .current_dir(&self.root)
            .env_remove("WJ_CAPS")
            .env_remove("WJ_AGENT")
            .env("WJ_CARGO_TARGET_ROOT", &self.cache)
            .output()
            .unwrap()
    }
}

#[test]
fn interpreted_dispatch_through_the_wji_doubles_the_buffer() {
    let o = Project::new().wj(&["test", "--interpret", "tests"]);
    let t = text(&o);
    assert!(o.status.success() && t.contains("1 passed"), "{t}");
}

#[test]
fn compiled_dispatch_through_the_wji_doubles_the_buffer() {
    let o = Project::new().wj(&["test", "--compiled", "tests"]);
    let t = text(&o);
    assert!(o.status.success() && t.contains("1 passed"), "{t}");
}
