# jit_sibling_helper

Every mode prints `400`: the tree walker, the closure engine (`--no-jit`), machine code (the default interpreted run) and the
compiled build. Machine code once stopped with `can't resolve symbol wj_floor_div_..`: a hot function went into the
machine-code module without the helper of a sibling file that it calls. It needs two files, so it is a package and not a row
of the corpus. Owner: interpreter. Gate: `tests/drift_gap_programs_test.rs`.
