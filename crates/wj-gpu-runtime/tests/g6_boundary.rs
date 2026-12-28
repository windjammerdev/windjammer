//! G6: no GPU-library type crosses the package boundary (design/wj-gpu.md section 6).
//!
//! The public API of `wj_gpu` and its `.wji` surface must contain no `wgpu`, `naga`, `objc` or `ash`
//! identifier. Every `.rs` file under `src/` is scanned, in every subfolder. `wgpu_backend.rs` may use wgpu
//! inside its bodies, but every `pub` declaration in it is scanned, and `lib.rs` must keep the module private.
//! The scanner has its own self-tests below (a planted `pub fn raw(&self) -> &wgpu::Device` must be flagged),
//! and `scripts/verify-wj-gpu-mutations.sh` plants that mutant in the real tree and requires this gate red.
mod common;
use common::*;
use std::fs;
use std::path::{Path, PathBuf};
use wj_gpu::backend::*;
use wj_gpu::Device;

const BANNED: [&str; 4] = ["wgpu", "naga", "objc", "ash"];

/// Replace comments and string literals with spaces (newlines kept), so only code identifiers remain.
fn code_only(text: &str) -> String {
    let b: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let next = b.get(i + 1).copied().unwrap_or('\0');
        if c == '/' && next == '/' {
            while i < b.len() && b[i] != '\n' {
                i += 1;
            }
        } else if c == '/' && next == '*' {
            let mut depth = 0;
            while i < b.len() {
                if b[i] == '/' && b.get(i + 1) == Some(&'*') {
                    depth += 1;
                    i += 2;
                } else if b[i] == '*' && b.get(i + 1) == Some(&'/') {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    if b[i] == '\n' {
                        out.push('\n');
                    }
                    i += 1;
                }
            }
        } else if c == '"' {
            i += 1;
            while i < b.len() && b[i] != '"' {
                if b[i] == '\\' {
                    i += 1;
                }
                if i < b.len() && b[i] == '\n' {
                    out.push('\n');
                }
                i += 1;
            }
            i += 1;
            out.push(' ');
        } else {
            out.push(c);
            i += 1;
        }
    }
    out
}

fn identifiers(code: &str) -> Vec<String> {
    let mut ids = Vec::new();
    let mut cur = String::new();
    for c in code.chars().chain(std::iter::once(' ')) {
        if c.is_alphanumeric() || c == '_' {
            cur.push(c);
        } else if !cur.is_empty() {
            ids.push(std::mem::take(&mut cur));
        }
    }
    ids
}

fn banned_in(code: &str) -> Vec<String> {
    identifiers(code).into_iter().filter(|id| BANNED.contains(&id.as_str())).collect()
}

/// The text of each public declaration: from `pub` (not `pub(crate)`) to the end of its signature or field.
fn public_declarations(code: &str) -> Vec<String> {
    let mut decls = Vec::new();
    let chars: Vec<char> = code.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let at_word_start = i == 0 || !(chars[i - 1].is_alphanumeric() || chars[i - 1] == '_');
        let rest: String = chars[i..chars.len().min(i + 4)].iter().collect();
        if at_word_start && rest == "pub " {
            let tail: String = chars[i..].iter().collect();
            let mut after_pub = tail["pub ".len()..].split_whitespace();
            let is_fn = after_pub.find(|w| !["const", "async", "unsafe", "extern"].contains(w)) == Some("fn");
            // A fn signature ends at its body or `;`; any other item ends at `{`, `;`, `,` or the closing `}`.
            let ends: &[char] = if is_fn { &['{', ';'] } else { &['{', ';', ',', '}'] };
            let end = tail.find(ends).unwrap_or(tail.len());
            decls.push(tail[..end].to_string());
            i += 4;
        } else {
            i += 1;
        }
    }
    decls
}

fn rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            rs_files(&p, out);
        } else if p.extension().map(|e| e == "rs").unwrap_or(false) {
            out.push(p);
        }
    }
}

/// Offenders over a set of (name, text) sources. `backend_file` names the one file whose bodies may use
/// the GPU library: only its public declarations are scanned.
fn leaks(sources: &[(String, String)], backend_file: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (name, text) in sources {
        let code = code_only(text);
        let scanned: Vec<String> =
            if name.ends_with(backend_file) { public_declarations(&code) } else { vec![code] };
        for chunk in scanned {
            for id in banned_in(&chunk) {
                out.push(format!("{}: `{}`", name, id));
            }
        }
    }
    out
}

fn crate_sources() -> Vec<(String, String)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    rs_files(&root.join("src"), &mut files);
    assert!(files.len() >= 8, "the scan found only {} source files; is the path wrong?", files.len());
    let mut out: Vec<(String, String)> =
        files.iter().map(|p| (p.strip_prefix(root).unwrap().display().to_string(), fs::read_to_string(p).unwrap())).collect();
    out.push(("wj_gpu.wji".to_string(), fs::read_to_string(root.join("wj_gpu.wji")).unwrap()));
    out
}

/// A hand-written backend proves the trait is implementable, and object-safe, from plain data alone.
struct Counting {
    calls: u32,
}

impl Backend for Counting {
    fn info(&self) -> AdapterInfo {
        AdapterInfo {
            name: "Counting".into(),
            backend: "test".into(),
            driver: String::new(),
            device_type: "discrete".into(),
            vendor_id: 0,
            device_id: 0,
        }
    }
    fn limits(&self) -> Limits {
        Limits::WEBGPU_DEFAULT
    }
    fn features(&self) -> Features {
        Features::NONE
    }
    fn create_buffer(&mut self, _k: BufferKind, _s: u64) -> Result<u64, String> {
        self.calls += 1;
        Ok(self.calls as u64)
    }
    fn write_buffer(&mut self, _i: u64, _o: u64, _d: &[u8]) -> Result<(), String> {
        Ok(())
    }
    fn read_buffer(&mut self, _i: u64, _o: u64, l: u64) -> Result<Vec<u8>, String> {
        Ok(vec![7; l as usize])
    }
    fn create_texture(&mut self, _d: &TextureDesc) -> Result<u64, String> {
        Err("none".into())
    }
    fn write_texture(&mut self, _i: u64, _m: u32, _d: &[u8]) -> Result<(), String> {
        Ok(())
    }
    fn read_texture_padded(&mut self, _i: u64, _m: u32) -> Result<PaddedImage, String> {
        Err("none".into())
    }
    fn create_shader(&mut self, _w: &str) -> Result<u64, String> {
        Err("none".into())
    }
    fn create_compute_pipeline(&mut self, _s: u64, _e: &str) -> Result<u64, String> {
        Err("none".into())
    }
    fn create_render_pipeline(&mut self, _d: &RenderPipelineDesc) -> Result<u64, String> {
        Err("none".into())
    }
    fn submit(&mut self, _p: &PassDesc) -> Result<(), String> {
        Ok(())
    }
    fn release(&mut self, _k: ResourceKind, _i: u64) {}
    fn release_all(&mut self) {}
    fn live_resources(&self) -> u64 { self.calls as u64 }
}

#[test]
fn a_plain_data_backend_drives_the_device() {
    let mut d = Device::new(Box::new(Counting { calls: 0 })).unwrap();
    let b = d.create_buffer("storage", 4).unwrap();
    assert_eq!(d.read_buffer(b, 0, 4).unwrap(), vec![7, 7, 7, 7]);
}

#[test]
fn no_gpu_library_name_in_the_public_api_or_the_wji() {
    let leaked = leaks(&crate_sources(), "wgpu_backend.rs");
    assert!(leaked.is_empty(), "GPU library names leaked into the public surface: {:?}", leaked);
}

#[test]
fn the_wgpu_backend_module_is_private() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let lib = code_only(&fs::read_to_string(root.join("src/lib.rs")).unwrap());
    for line in lib.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        let public_mod = words.windows(3).any(|w| w[0] == "pub" && w[1] == "mod" && w[2].starts_with("wgpu_backend"));
        assert!(!public_mod, "wgpu_backend must stay a private module (reach it through Device::open): {}", line);
        let reexport = words.contains(&"pub") && words.contains(&"use") && line.contains("wgpu_backend");
        assert!(!reexport, "nothing from wgpu_backend may be re-exported: {}", line);
    }
}

// ---- Self-tests: the scanner must flag the design's own mutation and its relatives -------------------------

fn flagged(name: &str, text: &str) -> bool {
    !leaks(&[(name.to_string(), text.to_string())], "wgpu_backend.rs").is_empty()
}

#[test]
fn scanner_flags_the_design_mutant_a_raw_device_accessor() {
    assert!(flagged("src/device.rs", "impl Device { pub fn raw(&self) -> &wgpu::Device { &self.d } }"));
    assert!(flagged("src/device.rs", "#[cfg(feature = \"wgpu-backend\")]\npub fn raw(&self) -> &wgpu::Device { todo!() }"));
}

#[test]
fn scanner_flags_a_public_signature_in_the_backend_file_but_not_its_bodies() {
    assert!(flagged("src/wgpu_backend.rs", "impl WgpuBackend { pub fn raw(&self) -> &wgpu::Device { &self.d } }"));
    assert!(flagged("src/wgpu_backend.rs", "pub struct WgpuBackend { pub adapter: wgpu::Adapter }"));
    assert!(flagged("src/wgpu_backend.rs", "pub fn build(a: wgpu::Adapter) -> Result<WgpuBackend, String> { todo!() }"));
    assert!(flagged("src/wgpu_backend.rs", "pub type Raw = wgpu::Device;"));
    assert!(!flagged("src/wgpu_backend.rs", "pub fn open() -> Result<WgpuBackend, String> { let i = wgpu::Instance::default(); todo!() }\nfn private(a: wgpu::Adapter) {}"));
}

#[test]
fn scanner_flags_the_other_library_names_and_the_surface_file() {
    for name in ["naga", "objc", "ash"] {
        assert!(flagged("src/formats.rs", &format!("use {}::Thing;", name)), "{}", name);
    }
    assert!(flagged("wj_gpu.wji", "pub fn raw(&self) -> wgpu::Device"));
    assert!(flagged("src/sub/nested.rs", "type T = wgpu::Buffer;"));
}

#[test]
fn scanner_ignores_comments_and_strings_and_similar_words() {
    assert!(!flagged("src/device.rs", "// wgpu::Device is mentioned in prose\n/* naga */ fn ok() { let s = \"wgpu::Device\"; }"));
    assert!(!flagged("src/device.rs", "#[cfg(feature = \"wgpu-backend\")]\nfn ok() { let a = wgpu_backend_like; let b = splash; let c = ashes; }"));
}

#[test]
fn scan_recurses_into_subfolders() {
    let dir = std::env::temp_dir().join(format!("wj_gpu_g6_{}", std::process::id()));
    let nested = dir.join("a").join("b");
    fs::create_dir_all(&nested).unwrap();
    fs::write(nested.join("deep.rs"), "pub fn raw() -> &'static wgpu::Device { todo!() }").unwrap();
    let mut files = Vec::new();
    rs_files(&dir, &mut files);
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(files.len(), 1, "a file two folders down must be found");
}

#[test]
fn public_handles_are_plain_copy_data() {
    fn plain<T: Copy + Send + 'static>() {}
    plain::<wj_gpu::Handle>();
    let mut d = device();
    let h = d.create_buffer("uniform", 16).unwrap();
    let copy = h;
    assert_eq!(h, copy);
}

// ---- G6b: the `.wji` surface matches the crate, type for type ----------------------------------------------
//
// Every method on the `.wji` must be a public method of the crate's `impl Device` with the same receiver, parameter
// names and types, and return type under the surface mapping (`surface_type`). Every struct with fields on the `.wji`
// must have exactly those public fields in the crate, again type for type, and no private field; a struct written
// `{}` there must be opaque in the crate. Every crate type a `.wji` signature names is declared on the `.wji`. Every
// public `Device` method is either on the `.wji`, test-only (never allowed there), or on the short not-yet-surfaced
// list below. `scripts/verify-wj-gpu-mutations.sh` plants `open_fake` on the `.wji` and requires this red.

/// Test-only names: never on the surface.
const TEST_ONLY: [&str; 9] = [
    "FakeBackend",
    "FakeEntry",
    "FakeProgram",
    "open_fake",
    "open_allowing_software",
    "lifecycle_counters",
    "LifecycleCounters",
    "new",
    "Backend",
];

/// Public `Device` methods not on the surface yet: their parameter types (slices of tuples, arrays, the render spec)
/// have no surface spelling settled. They stay usable from Rust.
const NOT_YET_SURFACED: [&str; 3] = ["create_render_pipeline", "dispatch", "render"];

#[derive(Debug, PartialEq)]
struct Sig {
    name: String,
    receiver: String,
    params: Vec<(String, String)>,
    ret: String,
}

fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join("")
}

/// A Rust type as the surface spells it: `&str` and `String` are `string`, `&[T]` is `&Vec<T>`, lifetimes go.
fn surface_type(rust: &str) -> String {
    let mut t = squash(rust);
    for lt in ["&'a", "&'static"] {
        t = t.replace(lt, "&");
    }
    t = t.replace("&str", "string");
    let mut out = String::new();
    let mut word = String::new();
    for c in t.chars().chain(std::iter::once('\0')) {
        if c.is_alphanumeric() || c == '_' {
            word.push(c);
            continue;
        }
        out.push_str(if word == "String" { "string" } else { &word });
        word.clear();
        if c != '\0' {
            out.push(c);
        }
    }
    // `&[T]` -> `&Vec<T>`, innermost first.
    while let Some(start) = out.find("&[") {
        let mut depth = 0;
        let mut end = None;
        for (i, c) in out[start + 1..].char_indices() {
            match c {
                '[' => depth += 1,
                ']' => {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(start + 1 + i);
                        break;
                    }
                }
                _ => {}
            }
        }
        let end = end.expect("unbalanced `[`");
        let inner = out[start + 2..end].to_string();
        out = format!("{}&Vec<{}>{}", &out[..start], inner, &out[end + 1..]);
    }
    out
}

/// Split at commas outside `<>`, `()` and `[]`.
fn top_level_split(s: &str) -> Vec<String> {
    let (mut parts, mut cur, mut depth) = (Vec::new(), String::new(), 0i32);
    for c in s.chars() {
        match c {
            '<' | '(' | '[' => depth += 1,
            '>' | ')' | ']' => depth -= 1,
            _ => {}
        }
        if c == ',' && depth == 0 {
            parts.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    if !cur.trim().is_empty() {
        parts.push(cur);
    }
    parts
}

/// `pub fn name(params) -> ret`, in Rust or in the `.wji`; types are mapped by `map`.
fn parse_sig(decl: &str, map: fn(&str) -> String) -> Sig {
    let decl = decl.trim().trim_end_matches(['{', ';']).trim();
    let after = decl
        .strip_prefix("pub fn ")
        .unwrap_or_else(|| panic!("not a pub fn: {}", decl));
    let open = after.find('(').unwrap();
    let name = after[..open].trim().to_string();
    let mut depth = 0;
    let mut close = 0;
    for (i, c) in after.char_indices().skip(open) {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    close = i;
                    break;
                }
            }
            _ => {}
        }
    }
    let mut receiver = String::new();
    let mut params = Vec::new();
    for p in top_level_split(&after[open + 1..close]) {
        let p = p.trim();
        if p.ends_with("self") {
            receiver = squash(p);
        } else {
            let (n, t) = p
                .split_once(':')
                .unwrap_or_else(|| panic!("parameter without a type: {}", p));
            params.push((n.trim().to_string(), map(t)));
        }
    }
    let rest = after[close + 1..].trim();
    let ret = match rest.strip_prefix("->") {
        Some(r) => map(r),
        None => "()".to_string(),
    };
    Sig {
        name,
        receiver,
        params,
        ret,
    }
}

/// The body of the first `{ ... }` after `header` in `code`.
fn block_after<'c>(code: &'c str, header: &str) -> Option<&'c str> {
    let at = code.find(header)?;
    let open = at + code[at..].find('{')?;
    let mut depth = 0;
    for (i, c) in code[open..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&code[open + 1..open + i]);
                }
            }
            _ => {}
        }
    }
    None
}

/// The public methods declared at the top level of a block (bodies skipped).
fn pub_fns(block: &str, map: fn(&str) -> String) -> Vec<Sig> {
    let mut out = Vec::new();
    let mut depth = 0;
    let chars: Vec<char> = block.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '{' => depth += 1,
            '}' => depth -= 1,
            _ => {}
        }
        let starts =
            depth == 0 && (i == 0 || !(chars[i - 1].is_alphanumeric() || chars[i - 1] == '_'));
        if starts && chars[i..].iter().take(7).collect::<String>() == "pub fn " {
            let tail: String = chars[i..].iter().collect();
            // A signature ends at its body; on the `.wji` (no bodies) at the next declaration.
            let end = [tail.find('{'), tail[1..].find("pub fn ").map(|e| e + 1)]
                .into_iter()
                .flatten()
                .min()
                .unwrap_or(tail.len());
            out.push(parse_sig(&tail[..end], map));
            i += 7;
            continue;
        }
        i += 1;
    }
    out
}

/// Fields of `pub struct name { ... }`: `Some(fields)` with `(name, type, public)`, `None` if the struct is absent.
fn struct_fields(
    code: &str,
    name: &str,
    map: fn(&str) -> String,
) -> Option<Vec<(String, String, bool)>> {
    let header = format!("pub struct {} {{", name);
    let body = block_after(code, &header)?;
    let fields = top_level_split(body)
        .iter()
        .map(|f| f.trim())
        .filter(|f| !f.is_empty())
        .map(|f| {
            let (public, f) = match f.strip_prefix("pub ") {
                Some(rest) => (true, rest),
                None => (false, f),
            };
            let (n, t) = f
                .split_once(':')
                .unwrap_or_else(|| panic!("field without a type in {}: {}", name, f));
            (n.trim().to_string(), map(t), public)
        })
        .collect();
    Some(fields)
}

fn wji_struct_names(wji: &str) -> Vec<String> {
    let mut names = Vec::new();
    for (i, _) in wji.match_indices("pub struct ") {
        let rest = &wji[i + "pub struct ".len()..];
        names.push(
            rest[..rest
                .find(|c: char| !(c.is_alphanumeric() || c == '_'))
                .unwrap()]
                .to_string(),
        );
    }
    names
}

/// Every mismatch between a `.wji` text and the crate's sources (device.rs and backend.rs, comments stripped).
fn surface_mismatches(wji_text: &str, device_rs: &str, backend_rs: &str) -> Vec<String> {
    let wji = code_only(wji_text);
    let crate_code = format!("{}\n{}", code_only(device_rs), code_only(backend_rs));
    let identity: fn(&str) -> String = squash;
    let mut bad = Vec::new();

    for id in identifiers(&wji) {
        if TEST_ONLY.contains(&id.as_str()) {
            bad.push(format!("test-only `{}` is on the surface", id));
        }
    }

    let declared = wji_struct_names(&wji);
    for name in &declared {
        let wanted = struct_fields(&wji, name, identity).unwrap();
        let Some(actual) = struct_fields(&crate_code, name, surface_type) else {
            bad.push(format!(
                "struct `{}` is not a public struct of the crate",
                name
            ));
            continue;
        };
        if wanted.is_empty() {
            if actual.iter().any(|(_, _, public)| *public) {
                bad.push(format!(
                    "struct `{}` is opaque on the surface but has public fields in the crate",
                    name
                ));
            }
            continue;
        }
        let wanted: Vec<(String, String)> = wanted.into_iter().map(|(n, t, _)| (n, t)).collect();
        let private: Vec<&String> = actual
            .iter()
            .filter(|(_, _, p)| !p)
            .map(|(n, _, _)| n)
            .collect();
        if !private.is_empty() {
            bad.push(format!(
                "struct `{}` has private fields {:?}, so the surface cannot construct it",
                name, private
            ));
        }
        let actual: Vec<(String, String)> = actual.into_iter().map(|(n, t, _)| (n, t)).collect();
        if wanted != actual {
            bad.push(format!(
                "struct `{}` fields differ:\n  wji:   {:?}\n  crate: {:?}",
                name, wanted, actual
            ));
        }
    }

    let crate_fns = pub_fns(
        block_after(&crate_code, "impl Device {").expect("impl Device"),
        surface_type,
    );
    let wji_fns = pub_fns(block_after(&wji, "impl Device {").unwrap_or(""), identity);
    if wji_fns.is_empty() {
        bad.push("the surface declares no Device methods".to_string());
    }
    for w in &wji_fns {
        match crate_fns.iter().find(|c| c.name == w.name) {
            None => bad.push(format!(
                "`{}` is on the surface but not a public Device method",
                w.name
            )),
            Some(c) if c != w => bad.push(format!(
                "`{}` differs:\n  wji:   {:?}\n  crate: {:?}",
                w.name, w, c
            )),
            Some(_) => {}
        }
        for t in w
            .params
            .iter()
            .map(|(_, t)| t)
            .chain(std::iter::once(&w.ret))
        {
            for id in identifiers(t) {
                let is_crate_struct = struct_fields(&crate_code, &id, identity).is_some()
                    || crate_code.contains(&format!("pub struct {};", id));
                if is_crate_struct && !declared.contains(&id) {
                    bad.push(format!(
                        "`{}` names `{}`, which the surface does not declare",
                        w.name, id
                    ));
                }
            }
        }
    }
    for c in &crate_fns {
        let listed = wji_fns.iter().any(|w| w.name == c.name)
            || TEST_ONLY.contains(&c.name.as_str())
            || NOT_YET_SURFACED.contains(&c.name.as_str());
        if !listed {
            bad.push(format!("public Device method `{}` is neither on the surface nor listed as test-only or not yet surfaced", c.name));
        }
    }
    bad
}

fn source(rel: &str) -> String {
    fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(rel)).unwrap()
}

#[test]
fn g6b_the_wji_matches_the_crate_type_for_type() {
    let bad = surface_mismatches(
        &source("wj_gpu.wji"),
        &source("src/device.rs"),
        &source("src/backend.rs"),
    );
    assert!(
        bad.is_empty(),
        "wj_gpu.wji and the crate disagree:\n{}",
        bad.join("\n")
    );
}

// G6b self-tests: each kind of drift on a copy of the real `.wji` is flagged.

fn drifted(from: &str, to: &str) -> Vec<String> {
    let wji = source("wj_gpu.wji");
    assert_eq!(
        wji.matches(from).count(),
        1,
        "the self-test anchor `{}` must occur once",
        from
    );
    surface_mismatches(
        &wji.replacen(from, to, 1),
        &source("src/device.rs"),
        &source("src/backend.rs"),
    )
}

#[test]
fn g6b_flags_test_only_items() {
    for planted in [
        "pub fn open_fake() -> Result<Device, string>",
        "pub fn new(backend: FakeBackend) -> Result<Device, string>",
    ] {
        let bad = drifted(
            "pub fn live_resources(&self) -> u64",
            &format!("pub fn live_resources(&self) -> u64\n    {}", planted),
        );
        assert!(
            bad.iter().any(|b| b.contains("test-only")),
            "{}: {:?}",
            planted,
            bad
        );
    }
}

#[test]
fn g6b_flags_a_parameter_return_or_receiver_drift() {
    for (from, to) in [
        (
            "read_buffer(&mut self, h: Handle,",
            "read_buffer(&mut self, h: &Handle,",
        ),
        ("offset: u64, len: u64)", "offset: u64, len: u32)"),
        (
            "pub fn live_resources(&self) -> u64",
            "pub fn live_resources(&self) -> u32",
        ),
        ("pub fn limits(&self)", "pub fn limits(&mut self)"),
        (
            "pub fn features(&self) -> Features",
            "pub fn features(&self) -> Limits",
        ),
        (
            "data: &Vec<u8>) -> Result<(), string>\n    pub fn read_buffer",
            "data: Vec<u8>) -> Result<(), string>\n    pub fn read_buffer",
        ),
        (
            "pub fn release(&mut self, h: Handle) -> Result<(), string>",
            "pub fn release(&mut self, handle: Handle) -> Result<(), string>",
        ),
    ] {
        assert!(
            !drifted(from, to).is_empty(),
            "drift `{}` -> `{}` was not flagged",
            from,
            to
        );
    }
}

#[test]
fn g6b_flags_a_struct_field_drift() {
    for (from, to) in [
        ("    pub vendor_id: u32,", "    pub vendor_id: u64,"),
        ("    pub max_workgroup_size: (u32, u32, u32),", "    pub max_workgroup_size: (u32, u32),"),
        ("    pub precise_math: bool,\n", ""),
        ("    pub generation: u32,\n", "    pub generation: u32,\n    pub extra: u32,\n"),
        ("pub struct Device {}", "pub struct Device { pub serial: u32 }"),
        ("pub struct Handle {\n    pub device: u32,\n    pub index: u32,\n    pub generation: u32,\n}", "pub struct Handle {}"),
    ] {
        assert!(!drifted(from, to).is_empty(), "drift `{}` -> `{}` was not flagged", from, to);
    }
}

#[test]
fn g6b_flags_an_undeclared_type_and_an_unlisted_method() {
    let bad = drifted("pub struct Features {", "pub struct Unused {");
    assert!(
        bad.iter()
            .any(|b| b.contains("does not declare `Features`") || b.contains("names `Features`")),
        "{:?}",
        bad
    );
    let bad = drifted("    pub fn live_resources(&self) -> u64\n", "");
    assert!(
        bad.iter()
            .any(|b| b.contains("`live_resources` is neither")),
        "{:?}",
        bad
    );
}

#[test]
fn surface_type_maps_rust_spellings() {
    assert_eq!(surface_type("&str"), "string");
    assert_eq!(
        surface_type("Result<Vec<u8>, String>"),
        "Result<Vec<u8>,string>"
    );
    assert_eq!(surface_type("&[u8]"), "&Vec<u8>");
    assert_eq!(
        surface_type("&'a [(u32, u32, Handle)]"),
        "&Vec<(u32,u32,Handle)>"
    );
    assert_eq!(surface_type("(u32, u32, u32)"), "(u32,u32,u32)");
    assert_eq!(surface_type("Stringly"), "Stringly");
}
