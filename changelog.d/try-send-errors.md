### Fixed
- **Interpreter: `try_send` errors read as in Rust.** An error of `try_send` could not be printed with `${e}`, and on a closed channel it was a `SendError`; it is `TrySendError::Disconnected(..)` now, and a full channel is `TrySendError::Full(..)`.
