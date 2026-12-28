#!/bin/sh
# Mutation checks for the GPU worker's gates (design interp-gpu-worker.md §3.3): each mutation below breaks one
# control, and the named test must then fail. Run from the repository root (through the build slot on shared
# machines). Prints one line per mutation and exits non-zero if any mutation survives or does not apply.
# UNIX ONLY by default: the first list mutates spool.rs (descriptors, FIFOs, flock) and runs the unix-only tests (s1_, s3_).
# The mutants that exist only on Windows (spool_portable.rs share modes, the bell probe, the link-count check on a bell)
# are the Windows list: `WJ_MUT_WINDOWS=1 sh scripts/verify-gpu-worker-mutations.sh` (Git Bash on the Windows PC; needs
# perl) runs that list alone, and each of its tests is compiled only on Windows, so on any other OS the list reports
# NOT RUN and exits 3. SIGHUP, INT and TERM restore the tree and kill cargo's whole process tree (on Windows with
# taskkill /T, scripts/lib/kill-tree.sh).
set -u
# job control: each background cargo gets its own process group (restore kills the group)
set -m
SCRIPT_DIR=$(cd "$(dirname "$0")" && pwd)
. "$SCRIPT_DIR/lib/test-count.sh"
. "$SCRIPT_DIR/lib/kill-tree.sh"
TMPF=$(mktemp "${TMPDIR:-/tmp}/gpu-worker-mut.XXXXXX") || exit 2
C=crates/wj-gpu-worker
survivors=0
notrun=0
# mutate kill|spare ID FILE PERL-SUBSTITUTION TEST-ARGS... : apply, run, restore. `spare` marks a control another one
# backs up (the test must still pass: the other control holds).
# unmutate FILE: put the backup back and give it a new mtime. `mv` keeps the backup's mtime, which is older than the
# mutant's build, so cargo would treat the mutant binary as fresh and the next `cargo test` would run the mutant.
unmutate() {
    mv "$1.mutbak" "$1" && touch "$1"
}
mutate() {
    want=$1; id=$2; file=$3; expr=$4; shift 4
    cp "$file" "$file.mutbak" || exit 2
    perl -0pi -e "$expr" "$file"
    if cmp -s "$file" "$file.mutbak"; then
        echo "NOT APPLIED  $file  $expr"
        unmutate "$file"; survivors=$((survivors + 1)); return
    fi
    t0=$(date +%s)
    # in the background and waited for, so that a TERM reaches the trap at once, not after the build ends
    cargo test -q -p wj-gpu-worker "$@" >"$TMPF" 2>&1 &
    cpid=$!
    if wait "$cpid"; then r=passed; else r=failed; fi
    cpid=
    el="[$(( $(date +%s) - t0 )) s]"
    # a run that executed 0 tests (filter matched nothing / compiled out) proves nothing either way
    if [ "$r" = passed ] && [ "$(tc_sum "$TMPF")" -eq 0 ]; then
        echo "NOT RUN (tests compiled out)  $file  $expr  ($*)"; notrun=$((notrun + 1)); unmutate "$file"; return
    fi
    case "$want/$r" in
        kill/failed) echo "killed       $file  $expr  ($*)  $el" ;;
        spare/passed) echo "spared (ok)  $file  $expr  ($*)  $el" ;;
        *) echo "UNEXPECTED   $want $r  $file  $expr  ($*)"; survivors=$((survivors + 1)) ;;
    esac
    unmutate "$file"
}
# Safety: never leave a mutated tree behind. A leftover .mutbak means an earlier run died mid-mutation: refuse to start.
for f in $C/src/*.mutbak; do
    if [ -e "$f" ]; then rm -f "$TMPF"; echo "refusing to start: $f exists (an earlier run was killed mid-mutation; compare it with git, then restore it)" >&2; exit 2; fi
done
# $before: the working-tree diff of the mutated directory at the start, so the end check holds on a dirty tree too
before=$(git diff -- crates/wj-gpu-worker/src 2>/dev/null | cksum)
cpid=
start=$(date +%s)
restore() {
    # the whole tree: on Windows (Git Bash) cargo.exe and the test binaries are native, outside the POSIX group
    [ -n "$cpid" ] && kill_tree "$cpid" TERM
    rm -f "$TMPF"
    for f in $C/src/*.mutbak; do [ -e "$f" ] && unmutate "${f%.mutbak}"; done
}
# restore, then EXIT: a signal must end the script (a trap that only restores lets it go on to apply the next mutant)
trap 'restore' EXIT
trap 'restore; trap - EXIT; exit 130' INT TERM HUP
if [ "${WJ_MUT_WINDOWS:-}" != 1 ]; then
# S1: a job file reached through a second link is read
mutate kill s1-second-link $C/src/spool.rs 's/ \|\| st\.st_nlink != 0//' --test worker s1_
# S1 (defense in depth, expected to be spared by the link check): open job files following symlinks
mutate spare s1-nofollow $C/src/spool.rs 's/libc::O_RDONLY \| libc::O_NOFOLLOW \| libc::O_NONBLOCK/libc::O_RDONLY | libc::O_NONBLOCK/' --test worker s1_
# S2: results written by reopening out/ instead of through the descriptor opened at start
mutate kill s2-reopen-out $C/src/worker.rs 's/spool::write_file\(&sp\.out, &res,/spool::write_file(&spool::open_dir(\&root.join(OUT))?, \&res,/' --test worker s2_
# S3: a client bell that is a regular file is written
mutate kill s3-bell-regular-file $C/src/spool.rs 's/    if !is\(&stat\(&fd\)\?, libc::S_IFIFO\) \{\r?\n        return Err/    if false {\n        return Err/' --test worker s3_
# The portable spool (Windows; its unit tests run on every OS): a job file reached through a second link is read, and a job
# over the size cap is read
mutate kill pt-second-link $C/src/spool_portable.rs 's/ \|\| sys::links\(&f\)\.map_or\(true, \|n\| n != 1\)//' --lib hard_linked
mutate kill pt-too-big $C/src/spool_portable.rs 's/if md\.len\(\) > max \{\r?\n                return Err\(Refused::TooBig\)/if false {\n                return Err(Refused::TooBig)/' --lib hard_linked
# C1: a cap admits one past its limit
mutate kill c1-max-ops $C/src/kir.rs 's/if k\.ops\.len\(\) > caps\.max_ops/if k.ops.len() > caps.max_ops + 1/' --lib caps_fail_closed_at_the_limit
mutate kill c1-inflight $C/src/worker.rs 's/\*count > caps\.max_inflight_per_client/*count > caps.max_inflight_per_client + 1/' --test worker c1_one_client
# F1: device errors never stop the worker
mutate kill f1-errors-reset $C/src/worker.rs 's/\*self\.errors \+= 1;/*self.errors = 0;/' --test worker f1_device_faults
# N1: an environment read in the worker
mutate kill n1-env-read $C/src/worker.rs 's/\z/\nfn _probe() -> Option<String> { std::env::var("X").ok() }\n/' --test worker n1_
# V1: a load outside its buffer passes validation
mutate kill v1-load-bounds $C/src/kir.rs 's/return Err\(Invalid::Bounds\("a load reads outside its buffer"\)\);/return Ok(());/' --lib out_of_bounds_loads
# F3: a job file that cannot be opened (mode 000, a socket) ends the worker
# two layers back each other (spool refuses an unreadable entry, the worker skips any take_file error): each alone is spared
mutate spare f3-spool-unopenable $C/src/spool.rs 's/Err\(_\) => return Ok\(Err\(Refused::NotAJobFile\)\),\r?\n    \};/Err(e) => return Err(e),\n    };/' --test worker f3_
mutate spare f3-worker-skip $C/src/worker.rs 's/Err\(_\) \| Ok\(Err\(spool::Refused::NotAJobFile\)\) => continue,/Err(e) => return Err(e),\n                Ok(Err(spool::Refused::NotAJobFile)) => continue,/' --test worker f3_
# F3: a result that cannot be written (its name is a directory in out/) ends the worker
mutate kill f3-result-unwritable $C/src/worker.rs 's/if spool::write_file\(&sp\.out, &res, &proto::encode_reply\(&reply, width\)\)\.is_ok\(\) \{/spool::write_file(\&sp.out, \&res, \&proto::encode_reply(\&reply, width))?;\n            {/' --test worker f3_
# F4: a timeout the client's own deadline caused counts as a device fault
mutate kill f4-client-deadline $C/src/worker.rs 's/DeviceError::Timeout => deadline_ms as u64 >= self\.caps\.max_job_ms,/DeviceError::Timeout => true,/' --test worker f4_client_caused
# F4: a timeout under the worker's own cap is not counted
mutate kill f4-own-cap $C/src/worker.rs 's/DeviceError::Timeout => deadline_ms as u64 >= self\.caps\.max_job_ms,/DeviceError::Timeout => false,/' --test worker f4_a_timeout_under
# Resident buffers. Namespace: a name is looked up under every client, for read and bind, then for release
mutate kill res-namespace-read $C/src/residency.rs 's/self\.clients\.get\(client\)\?\.get\(&name\)\.copied\(\)/let _ = client; self.clients.values().find_map(|m| m.get(&name)).copied()/' --test worker one_client_cannot
mutate kill res-namespace-release $C/src/residency.rs 's/self\.clients\.get_mut\(client\)/self.clients.iter_mut().find(|(_, m)| m.contains_key(&name)).map(|(_, m)| m)/' --test worker one_client_cannot
# Caps: bytes per client, buffers per client, bytes over all clients
mutate kill res-byte-cap $C/src/residency.rs 's/if own > caps\.max_resident_bytes/if false/' --test worker resident_byte_cap
mutate kill res-buf-cap $C/src/residency.rs 's/if count > caps\.max_resident_bufs/if false/' --test worker resident_buffer_count_cap
mutate kill res-total-cap $C/src/residency.rs 's/if total > caps\.max_resident_total_bytes/if false/' --test worker resident_total_cap
# Release: the device keeps the slot; the name stays held
mutate kill res-release-frees $C/src/residency.rs 's/        dev\.free\(h\.slot\);\n/        let _ = dev;\n/' --test worker a_release_frees
mutate kill res-release-name-held $C/src/residency.rs 's/let Some\(h\) = mine\.remove\(&name\)/let Some(h) = mine.get(&name).copied()/' --test worker a_release_frees
# A departed client keeps its buffers
mutate kill res-departed-client $C/src/residency.rs 's/let keep = live\(client\);/let keep = live(client) || true;/' --test worker a_client_that_left
# Device loss: the names survive the destroyed device
mutate kill res-device-loss $C/src/worker.rs 's/            self\.dev\.reset\(\);\n/\n/' --test worker a_lost_device
# A failed run keeps the buffer it was writing
mutate kill res-failed-run $C/src/worker.rs 's/doomed\.extend\(/let _ = (/' --test worker a_failed_run
# Transport: a poll that finds no result removes the name anyway
mutate kill res-poll-removes-name $C/src/spool.rs 's/if !matches!\(&opened, Err\(e\) if e\.kind\(\) == io::ErrorKind::NotFound\)/if true/' --lib polling_for_a_result
# A namespace reset keeps the buffers
mutate kill res-namespace-reset $C/src/worker.rs 's/self\.held\.reset_client\(self\.client, self\.dev\);/let _ = self.client;/' --test worker a_namespace_reset
# The device's largest buffer is ignored
mutate kill res-device-max-buffer $C/src/residency.rs 's/if size > max_buffer \{/if size > max_buffer \&\& false {/' --test worker a_buffer_over_the_devices_largest
# the portable spool's name and root checks (their unit tests run on every OS)
mutate kill pt-dos-device $C/src/spool_portable.rs 's/ \|\| dos_device\(name\)//' --lib dos_device_names
# the root walk: a link above the tail, or a `..`, is let through (unix symlinks; the Windows list has the junction case)
mutate kill pt-root-link $C/src/spool_portable.rs 's/if sys::is_reparse\(&std::fs::symlink_metadata\(&at\)\?\) \{/if false \&\& sys::is_reparse(\&std::fs::symlink_metadata(\&at)?) {/' --lib a_link_anywhere_in_the_root
mutate kill pt-root-parent $C/src/spool_portable.rs 's/Component::CurDir \| Component::ParentDir => return Ok\(false\),/Component::CurDir | Component::ParentDir => at.push(c.as_os_str()),/' --lib a_link_anywhere_in_the_root
# entry names: non-ASCII, or a trailing dot or space (Windows strips it, so `a.` would be `a`)
mutate kill pt-non-ascii $C/src/spool_portable.rs 's/ \|\| !name\.is_ascii\(\)//' --lib entry_names_cannot_leave
mutate kill pt-trailing-dot $C/src/spool_portable.rs 's/ \|\| name\.ends_with\(\[\x27\.\x27, \x27 \x27\]\)//' --lib entry_names_cannot_leave
# a device refusal reaches the client as "unsupported job kind" again
mutate kill f1-unsupported-code $C/src/worker.rs 's/DeviceError::Unsupported => Code::DeviceUnsupported,/DeviceError::Unsupported => Code::Unsupported,/' --test worker f1_a_refused_kernel
# the reason list drops new reasons once full (the oldest are kept)
mutate kill gpu-reasons-full $C/src/gpu.rs 's/if self\.fallbacks\.len\(\) == MAX_REASONS \{\r?\n            self\.fallbacks\.remove\(0\);\r?\n        \}\r?\n        self\.fallbacks\.push\(why\);/if self.fallbacks.len() < MAX_REASONS {\n            self.fallbacks.push(why);\n        }/' --lib the_reason_list
# a kernel that fails validation, or a runtime call refused without a fault, leaves no reason
mutate kill gpu-validation-reason $C/src/gpu.rs 's/            self\.note\(format!\("the kernel failed validation: \{\}", e\.text\(\)\)\);\r?\n//' --lib a_kernel_that_fails_validation
mutate kill gpu-refused-reason $C/src/gpu.rs 's/                self\.note\(format!\("the device refused the call: \{err\}"\)\);\r?\n//' --lib a_refused_runtime_call
fi
if [ "${WJ_MUT_WINDOWS:-}" = 1 ]; then
# Windows list (Windows-only code: run on the Windows PC or the Windows runner)
# T4: the directory the worker holds is opened sharing delete, so it can be renamed away and replaced
mutate kill win-share-delete $C/src/spool_portable.rs 's/sys::share\(&mut o, sys::SHARE_RW\);\r?\n    sys::dir_semantics/sys::share(&mut o, sys::SHARE_ALL);\n    sys::dir_semantics/' --test worker s2_a_directory
# the bell probe: "somebody listens" always, so a file nobody holds open gets written and no worker is never reported
mutate kill win-bell-alive $C/src/spool_portable.rs 's/(pub fn alive\(dir: &Fd, name: &str\) -> bool \{\r?\n)/$1    return true;\n/' --test worker s3_a_bell_nobody
mutate kill win-no-worker $C/src/spool_portable.rs 's/(pub fn alive\(dir: &Fd, name: &str\) -> bool \{\r?\n)/$1    return true;\n/' --test worker no_worker_is_reported
# the root check: text comparison again (mixed separators and 8.3 names refused)
mutate kill win-root-text $C/src/spool_portable.rs 's/(pub fn is_canonical\(root: &Path\) -> io::Result<bool> \{\r?\n)/$1    return Ok(std::fs::canonicalize(root)? == root);\n/' --test worker win_mixed_separator_root_is_served
# the root walk trusts a name with the 8.3 shape (the old textual allowance): a junction named JUNC~1 is let through
mutate kill win-junction-short-name $C/src/spool_portable.rs 's/if sys::is_reparse\(&std::fs::symlink_metadata\(&at\)\?\) \{/if !n.to_string_lossy().contains(\x27~\x27) \&\& sys::is_reparse(\&std::fs::symlink_metadata(\&at)?) {/' --test worker win_a_junction_named_like_a_short_name
# a sharing violation is not recognized: a second worker on the same spool errors instead of standing down
mutate kill win-sharing-violation $C/src/spool_portable.rs 's/        e\.raw_os_error\(\) == Some\(32\)/        e.raw_os_error() == Some(-1)/' --test worker a_second_worker_on_the_same_spool
# the default root from the environment (%LOCALAPPDATA%) instead of the known-folder API with the process token
mutate kill win-known-folder $C/src/home.rs 's/(pub fn local_app_data\(\) -> Option<PathBuf> \{\r?\n)/$1    return std::env::var_os("LOCALAPPDATA").map(PathBuf::from);\n/' --test worker win_known_folder_not_env
# a bell with a second link is written
mutate kill win-bell-second-link $C/src/spool_portable.rs 's/    if sys::links\(&f\)\? != 1 \{\r?\n        return Err\(bad\("a bell with more than one link"\)\);\r?\n    \}\r?\n//' --lib a_bell_with_a_second_link
fi
echo "survivors: $survivors  not run: $notrun; total $(( $(date +%s) - start )) s"
# the tree must be as it was before the run
after=$(git diff -- crates/wj-gpu-worker/src 2>/dev/null | cksum)
if [ "$before" != "$after" ] || ls $C/src/*.mutbak >/dev/null 2>&1; then
    echo "FAIL: the tree under $C/src differs from its state at the start" >&2; exit 3
fi
[ "$survivors" -eq 0 ] || exit 1
# a mutant that never ran is not a pass: exit 3
[ "$notrun" -eq 0 ] || exit 3
