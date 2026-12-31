# Heuristic allowlist

One fragment per allowlisted entry, mirroring the source tree: `<section>/<source path>.toml`, each holding exactly one
dotted row such as `name_matches."src/a.rs" = 3`. Concatenating the fragments in byte order of their paths (see
`scripts/ci/frag_cat.sh`) yields one valid TOML document with the sections `conventions`, `name_matches`,
`match_arm_names` and `fallback_legacy`. Raising a ceiling needs a `# ratchet-raise N: reason` line above the row in its
own fragment. Adding or editing one entry touches one file, so two PRs that change different entries never conflict.
