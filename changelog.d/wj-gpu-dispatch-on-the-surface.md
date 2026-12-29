### Added
- **`wj_gpu` dispatches compute work from `.wj`.** The `wj_gpu` surface declares `Device::dispatch` and takes `Handle` by value as an `@copy` type, so a program binds buffers, runs a compute pipeline and reads the result back; a test drives it on the fake backend, interpreted and compiled.

### Fixed
- **Compiled calls to methods of crate types pass each argument as the surface declares it.** Surface methods now publish their `self` slot, so a `string` argument is borrowed as `&str` and the receiver is no longer cloned; before, each argument took the next parameter's passing.
