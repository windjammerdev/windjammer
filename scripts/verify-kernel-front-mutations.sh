#!/bin/sh
# Mutation checks for the kernel front end (src/kernel/front.rs) and its host/device boundary (src/check): each mutant
# disables one device-subset rule (WJ0300-WJ0305), plants an accepted heap allocation, static or undeclared name, or
# exempts a kernel file's host code from the host passes, and the `kernel_front` tests must then fail. Run from the
# repository root (through the build slot on shared machines). Prints one line per mutant and exits 1 if any
# mutant survives or does not apply, 3 if a mutant's tests did not run.
set -u
SCRIPT_DIR=$(cd "$(dirname "$0")" && pwd)
. "$SCRIPT_DIR/lib/test-count.sh"
TMPF=$(mktemp "${TMPDIR:-/tmp}/kernel-front-mut.XXXXXX") || exit 2
F=src/kernel/front.rs
survivors=0
notrun=0
# mutate FILE PERL-SUBSTITUTION CARGO-TEST-ARGS... : apply, run, restore; the tests must fail.
mutate() {
    file=$1; expr=$2; shift 2
    cp "$file" "$file.mutbak" || exit 2
    perl -0pi -e "$expr" "$file"
    if cmp -s "$file" "$file.mutbak"; then
        echo "NOT APPLIED  $file  $expr"
        mv "$file.mutbak" "$file"; survivors=$((survivors + 1)); return
    fi
    if cargo test -q "$@" >"$TMPF" 2>&1; then
        # exit 0 with 0 tests run proves nothing: not a survivor, not a kill
        if [ "$(tc_sum "$TMPF")" -eq 0 ]; then
            echo "NOT RUN (no tests ran)  $file  $expr  ($*)"; notrun=$((notrun + 1))
        else
            echo "SURVIVED     $file  $expr  ($*)"; survivors=$((survivors + 1))
        fi
    else
        echo "killed       $file  $expr  ($*)"
    fi
    mv "$file.mutbak" "$file"
}
trap 'rm -f "$TMPF"; for f in src/kernel/*.mutbak src/check/*.mutbak; do [ -e "$f" ] && mv "$f" "${f%.mutbak}"; done' EXIT INT TERM
T="--release --test all -- kernel_front"
# one mutant per rule: the rule's findings are dropped
for code in HEAP STRING TRAIT_OBJECT RECURSION PANIC NOT_DEVICE; do
    mutate $F "s/(    fn report\(&mut self, code: &'static str, at: Site, message: String, label: &str, help: &str, note: &str\) \{\n)/\$1        if code == $code {\n            return;\n        }\n/" $T
done
# planted: a heap allocation inside a kernel is accepted (a `Vec<T>` classifies as its element type)
mutate $F 's/Type::Vec\(_\) => Err\(Reject::Heap\(show\(t\)\)\),/Type::Vec(inner) => self.classify(inner, depth),/' $T
# planted: a recursive call is not recorded, so no cycle is found
mutate $F 's/self\.calls\.entry\(self\.current\.clone\(\)\)\.or_default\(\)\.push\(\(name\.clone\(\), site\)\);/let _ = site;/' $T
# planted: a name device code does not declare (or a `static`) is accepted as an untyped variable
mutate $F 's/                self\.global\(e, name\)\n/                KExpr::new(KExprKind::Var(name.clone()), None)\n/' $T
# planted: a module `static` is read like a local
mutate $F 's/(        if self\.statics\.contains\(name\) \{\n)/$1            return KExpr::new(KExprKind::Var(name.to_string()), None);\n/' $T
# planted: a `const` of any device type (an enum, a struct) is inlined
mutate $F 's/Ok\(k\) if is_plain_data\(&k\) => /Ok(k) => /' $T
# planted: the old whole-file exemption: a file with a kernel skips every host pass (WJ0173, WJ0051, ...)
mutate src/check/project.rs 's/(pub\(super\) fn is_shader\(p: &Parsed\) -> bool \{\n)/$1    if crate::kernel::has_kernels(&p.program) {\n        return true;\n    }\n/' $T
# planted: the host passes drop everything in a kernel file, not just its device units
mutate src/check/kernels.rs 's/units\.iter\(\)\.any\(\|&\(a, b\)\| a <= s\.line_start && s\.line_start <= b\)/!units.is_empty()/' $T
echo "survivors: $survivors  not run: $notrun"
[ "$survivors" -eq 0 ] || exit 1
# a mutant that never ran is not a pass: exit 3 so a gate cannot mistake it for success
[ "$notrun" -eq 0 ] || exit 3
