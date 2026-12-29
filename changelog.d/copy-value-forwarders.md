### Fixed
- **A `Copy` struct handed on to `contains` or a like method is passed by value.** `fn has(self, e: Entity) -> bool { self.entities.contains(e) }` used to take `&Entity` while its callers passed an `Entity`, so the compiled program did not build.
