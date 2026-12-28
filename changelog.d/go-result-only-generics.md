### Fixed
- **Generic methods whose type parameter appears only in the result compile to Go.** A call of `fn list<T>(self) -> Vec<T>` no longer fails with "cannot infer T".
