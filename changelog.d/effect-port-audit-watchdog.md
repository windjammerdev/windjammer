### Tests
- **The effect-port audit passes again.** It lists the `wj test --timeout` watchdog's clock read and an ignored wire test's temp-directory write, with the reason neither is a value a program can read, so the interpreter's host-read audit no longer fails on trunk.
