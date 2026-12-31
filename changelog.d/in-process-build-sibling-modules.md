### Fixed
- **A manifest-less multi-file `main.wj` gets the same WJ0003 width predictions in `wj check` and `wj run --interpret` as its `wj build` output implies.** The in-process build behind those predictions now names the entry's sibling modules the way `wj build <file>` does, so both generate the same program.
