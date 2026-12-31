### Fixed
- **A value kept by an associated constructor is owned.** A function that passes a parameter to `Item::new(value)` now takes it by value, as it already did for `Item { value }`; it used to be lent.
