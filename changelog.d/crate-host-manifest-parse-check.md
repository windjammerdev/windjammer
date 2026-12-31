### Fixed
- **A generated package crate's `Cargo.toml` that does not parse is reported by name.** The check that the manifest written for a package crate parses was dropped in an earlier merge; it is back, so such a manifest stops the host with an error naming the crate instead of a Cargo error about the host.
