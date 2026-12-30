### Fixed
- **`wj check` knows `Command::current_dir`.** A call chained on `std::process::Command` (as in `std::process::run_in_dir`) no longer reports WJ0015, "no method named `current_dir`".
