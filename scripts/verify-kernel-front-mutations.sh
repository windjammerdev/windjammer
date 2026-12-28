#!/bin/sh
# Mutation checks for the kernel front end (src/kernel/front.rs) and its host/device boundary (src/check): each mutant
# disables one device-subset rule (WJ0300-WJ0305), plants an accepted heap allocation, static or undeclared name, or
# widens what the host passes drop in a kernel file (by unit, code, name or extent), and the `kernel_front` tests must
# then fail. Run from the repository root (through the build slot on shared machines). Prints one line per mutant and
# exits 1 if any mutant survives or does not apply, 3 if a mutant's tests did not run.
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
K=src/check/kernels.rs
# planted: everything a host pass reports inside a device unit is dropped (no code or name check)
mutate $K 's/        if !UNRESOLVED_NAME\.contains\(&d\.code\.as_str\(\)\) \{\n            return false;\n        \}\n//; s/        inside && text\.get\(s\.byte_start\.\.s\.byte_end\)\.is_some_and\(\|name\| self\.prelude\.contains\(name\)\)\n/        let _ = (text, UNRESOLVED_NAME);\n        inside\n/' $T
# planted: any unresolved-name finding inside a device unit is dropped, whatever the name
mutate $K 's/text\.get\(s\.byte_start\.\.s\.byte_end\)\.is_some_and\(\|name\| self\.prelude\.contains\(name\)\)/text.get(s.byte_start..s.byte_end).is_some()/' $T
# planted: a prelude name the host passes cannot find is dropped anywhere in a kernel file, host code included
mutate $K 's/let inside = units\.iter\(\)\.any\(\|&\(a, b\)\| a <= s\.line_start && s\.line_start <= b\);/let inside = !units.is_empty();/' $T
# planted: the host passes drop every finding in a kernel file, not just in its device units
mutate $K 's/    fn explained\(&self, d: &Diagnostic\) -> bool \{\n/    fn explained(&self, d: &Diagnostic) -> bool {\n        if d.primary_span.as_ref().is_some_and(|s| self.files.contains_key(&s.file)) {\n            return true;\n        }\n/' $T
# planted: a unit's range runs to where the next item starts (the item location after its closing `}`)
mutate $K 's/Some\(\(e\.line, e\.end_line\)\)/Some((e.line, e.end_line + 1))/' $T
# planted: a unit's range starts after its first line (the previous item's location)
mutate $K 's/Some\(\(e\.line, e\.end_line\)\)/Some((e.line + 1, e.end_line))/' $T
echo "survivors: $survivors  not run: $notrun"
[ "$survivors" -eq 0 ] || exit 1
# a mutant that never ran is not a pass: exit 3 so a gate cannot mistake it for success
[ "$notrun" -eq 0 ] || exit 3
