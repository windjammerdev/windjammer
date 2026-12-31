### Fixed
- **A path dependency's mixed `&str` and `String` formals survive an importer's all-borrowed view.** When a file that calls such a function is merged into the build's signature registry, its call-site `&String` no longer counts as the defining module demoting that parameter, so the owned `String` formal is kept and the call passes the string by value as the function expects.
