### Fixed
- **Borrow hints from plain calls follow the caller's scope.** A plain call `note(c, text)` now suggests borrowing only to the `note` its own module declares or imports. It no longer reaches a same-named function of a sibling module, a trait's static function, or any free function when `note` is a local closure or parameter.
