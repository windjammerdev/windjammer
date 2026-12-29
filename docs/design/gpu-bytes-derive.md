---
status: current
last_verified: f27113c8ac5c
---
# `@derive(GpuBytes)`: a struct's GPU byte view, on request

A struct that is uploaded to the GPU as a uniform or storage buffer asks for its byte view by listing `GpuBytes` in
its `@derive(..)`:

```go
@derive(GpuBytes)
pub struct CameraUniforms {
    pub view_proj: [f32; 16],
    pub position: [f32; 4],
    pub exposure: f32,
    pub frame: u32,
}

let bytes = camera.to_bytes()   // Vec<u8>, ready for a buffer write
```

The derive gives the struct one method, `to_bytes(self) -> Vec<u8>`. A struct without the derive has no `to_bytes`
in any engine. `wj check`, the interpreter and the Rust backend all read the one definition in
[`src/gpu_bytes.rs`](../../src/gpu_bytes.rs), so they agree on which structs have the method and on its bytes.

## Spelling

`GpuBytes` sits beside the other traits in `@derive(..)`, the existing derive syntax, so it reads as one more thing
the struct declares about itself. The name says what it gives (bytes) and what they are for (the GPU). `GpuBytes` is not a Rust trait: the Rust backend never writes it
into `#[derive(..)]`, and a `@derive(GpuBytes)` alone leaves the struct's inferred traits (`Clone`, `Copy`, `Debug`,
...) exactly as a struct without `@derive`. Only `@derive(..)` asks for the byte view.

## Allowed field types

| Field type | Bytes |
|---|---|
| `f32`, `i32`, `u32` | 4 |
| `f64`, `i64`, `u64` | 8 |
| `float` (f64), `int` (i64), `uint` (u64), `int32` (i32) | 8, 8, 8, 4 |
| `i16`, `u16` | 2 |
| `i8`, `u8` | 1 |
| `bool` | 4: the `u32` 1 for `true`, 0 for `false` (GPU booleans are 32-bit) |
| `[T; N]` for an allowed `T` (nested arrays and `[bool; N]` included) | `N` times the size of `T` |

Every other type is refused: `usize` and `isize` (their width changes with the target, 4 bytes on wasm32), strings,
lists, maps, options, tuples, other structs, enums, aliases and type parameters. A struct with no named fields (a unit
or tuple struct) and a generic struct are refused too.

## Errors at the derive

`wj check`, `wj build`, `wj test` and `wj run --interpret` refuse these at the struct, before any code is generated or
run ([`src/check/gpu_bytes.rs`](../../src/check/gpu_bytes.rs), also run by `check::build_gates::stop`):

- **WJ0017** (trait bound not satisfied), `trait bound not satisfied: \`Label: GpuBytes\``: a field type the derive does
  not allow, a struct without named fields, or a generic struct. The label names the field.
- **WJ0017** also refuses `GpuBytes` listed in `@auto(..)`: `@auto` derives Rust traits, and the byte view has one
  spelling. The fix (`wj check --fix`) moves the name to `@derive(GpuBytes)`. No engine gives `to_bytes` for it, and
  the Rust backend never writes it into `#[derive(..)]`.
- **WJ0021** (duplicate definition): the struct also writes its own `to_bytes` in an `impl` block. Keep one: drop
  `GpuBytes` from the derive list to keep the hand-written method, or delete it to keep the derived one.

A struct without the derive that calls `.to_bytes()` gets the usual unknown-method error (WJ0015) from `wj check`.

## Byte layout

Fields are written in declaration order, each in the host's native byte order (`to_ne_bytes`), with no padding between
fields and none at the end. An array is its elements in order. The generated Rust is:

```rust
impl CameraUniforms {
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut __bytes = Vec::with_capacity(88);
        for __el in &self.view_proj {
            __bytes.extend_from_slice(&__el.to_ne_bytes());
        }
        for __el in &self.position {
            __bytes.extend_from_slice(&__el.to_ne_bytes());
        }
        __bytes.extend_from_slice(&self.exposure.to_ne_bytes());
        __bytes.extend_from_slice(&self.frame.to_ne_bytes());
        __bytes
    }
}
```

A `bool` field is written as `(if self.flag { 1u32 } else { 0u32 }).to_ne_bytes()` (`*__el` for an array element),
and an array nested in an array loops over `__el.iter()`. The layout is packed, not
WGSL/std140-aligned: a struct whose shader-side declaration needs padding declares the padding fields itself (for
example `pub _pad: [f32; 3]`), as the engine's uniform structs do today.

The interpreter builds the same bytes from each field's declared type: an `f32` field is encoded bit for bit from its
stored value, an integer field is truncated to its declared width, and a `bool` is the 4-byte `u32` 1 or 0.
`tests/gpu_bytes_derive_test.rs` pins the 32 bytes of a struct with an `f32`, `u32`, `i32`, `bool` and `[f32; 4]` in
both engines, and the 12 bytes of a `[bool; 2]` with a nested `[[u8; 2]; 2]`.

## Backends

| Engine | `to_bytes` of a `@derive(GpuBytes)` struct |
|---|---|
| `wj check` | known method of the struct (`check/semantic/index.rs`) |
| Interpreter | built in (`interpreter/call.rs`, `Interpreter::gpu_bytes`) |
| Rust backend | generated impl (`codegen/rust/item_generation.rs`) |
| Go and JavaScript backends | a compile error naming the derive: the portable lowering has no byte encoding of floats yet |

## What changed

Before this derive, the Rust backend generated `to_bytes` for every non-empty struct whose fields were all numeric
(`usize` and `isize` included), `bool` or fixed arrays of them, without the struct asking. `wj check` and the interpreter did not know about it, so a
`.to_bytes()` call compiled but `wj check` reported it as an unknown method. That implicit generation is removed:
a struct uploaded to the GPU now lists `GpuBytes` in its `@derive(..)`.
