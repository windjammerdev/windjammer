#!/bin/sh
# frag_cat.sh DIR: print every fragment file under DIR, in byte order of the path. A fragment is a *.toml or *.txt
# file (README.md, .DS_Store and editor backups are not), and each is printed ending with a newline so no fragment
# runs into the next one's first line.
# The hot data files of the repo are folders of one-entry fragments (docs/heuristic-allowlist.d,
# .config/known-test-failures.d, .config/publish-baseline.d), so two pull requests that touch different entries
# touch different files. A reader that wants the whole list calls this and filters comments itself.
# Exit: 0 printed, 4 usage or find failed (an empty list is never printed for an unreadable folder).
set -eu
[ $# -eq 1 ] && [ -d "$1" ] || { echo "usage: frag_cat.sh DIR" >&2; exit 4; }
list=$(find "$1" -type f \( -name '*.toml' -o -name '*.txt' \)) || { echo "frag_cat.sh: find failed under $1" >&2; exit 4; }
[ -n "$list" ] || exit 0
printf '%s\n' "$list" | LC_ALL=C sort | while IFS= read -r f; do
  cat "$f"
  [ -z "$(tail -c 1 "$f")" ] || echo
done
