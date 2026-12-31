# Open compiler bugs in the friction corpus

Every event that `replay.wj` finds still failing on the current compiler (`open-compiler-bug`: `wj check` accepts the
program, the compiled build rejects it) has a line here with the stream that owns the fix. `replay.wj` and
`tests/agent_cost_ratchet_test.rs` fail when an open event is missing; delete a line when the replay reports the event
`fixed`. Owner streams: `closure-values` (codegen of closures and blocks used as values), `ownership` (ownership and
String inference), `adapters` (iterator adapters and collect), `widths` (integer width solver), `traits`, `std-surface`.
Programs: `events/<id>/main.wj`; minimal repros of the pilot-6 classes are in `docs/drift/pilot6-repros/`.

Status 2026-12-28: a replay at 5abeb42e5506 found none open. Two of the three events listed before are `fixed`, and
`p3-t050-F-0-c00` (`len` on a split iterator) is now an error of `wj check` with a fix (WJ0035).

| Event | Owner stream | Class | First error on the current compiler |
|---|---|---|---|
