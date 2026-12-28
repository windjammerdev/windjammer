### Changed
- **The JavaScript and Go targets refuse a type name that nothing declares.** `Set<int>` or `unit` without a declaration is now a compile error on those targets (use `HashSet` or `()`); they were silently read as other types.
