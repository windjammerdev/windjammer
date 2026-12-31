### Fixed
- **A method whose `string` parameter is emitted as `&str` publishes that formal.** The registry entry's formals now carry the `&str`, as a free function's do, so a layered merge keeps the method's demotion instead of losing it to an owned `String` snapshot.
