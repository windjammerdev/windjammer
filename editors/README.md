# Editor support

| Directory | What it is |
|---|---|
| `textmate/` | The TextMate grammar for Windjammer (`source.wj`, files `*.wj`), used by GitHub Linguist, VS Code and any TextMate-compatible editor. `samples/Windjammer/` holds real programs for Linguist and for eyeballing highlighting. |
| `vim/` | Vim syntax, filetype detection and ftplugin. |
| `intellij/` | IntelliJ notes. |

## The grammar is generated

`textmate/windjammer.tmLanguage.json` (and the identical copy at `vscode-extension/syntaxes/windjammer.tmLanguage.json`)
is not edited by hand. `tools/docs_truth/gen_grammar.rs` writes it from the compiler's own tables: the keyword table in
`src/lexer/keywords.rs`, the operators and punctuation the lexer produces, and the numeric type names. When a keyword or
operator is added to the compiler, regenerate:

    scripts/docs_gen.sh --grammar      # same as: cargo run --release --bin wj-docs -- gen-grammar

The docs gate (`scripts/docs_gen.sh --verify`, `wj-docs gen --check`, `cargo test --test docs_truth_test`) fails when a
committed copy differs from the generator output, and a test checks that every lexer keyword appears in the grammar.
