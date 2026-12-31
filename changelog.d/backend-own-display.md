### Fixed
- **`"${value}"` of an enum with its own `to_string(self) -> string` works in Go and JavaScript builds.** A `to_string` that is an associated function or takes arguments no longer counts as the type's text: printing the value is refused (WJ0209) instead of failing when the built program is compiled or run.
