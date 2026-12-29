#!/bin/sh
# frag_cat.sh DIR: print every fragment file under DIR, in byte order of the path (README.md is not a fragment).
# The hot data files of the repo are folders of one-entry fragments (docs/heuristic-allowlist.d,
# .config/known-test-failures.d, .config/publish-baseline.d), so two pull requests that touch different entries
# touch different files. A reader that wants the whole list calls this and filters comments itself.
set -eu
[ $# -eq 1 ] && [ -d "$1" ] || { echo "usage: frag_cat.sh DIR" >&2; exit 4; }
find "$1" -type f ! -name README.md | LC_ALL=C sort | while IFS= read -r f; do cat "$f"; done
