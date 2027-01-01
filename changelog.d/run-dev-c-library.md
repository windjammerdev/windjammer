### Fixed
- **`wj run` of a libc `extern fn`.** The compiled-fallback check now asks whether the C library can serve the signature, so this tree builds again.
