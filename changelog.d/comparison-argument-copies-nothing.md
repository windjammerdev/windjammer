### Fixed
- **A comparison given to a function no longer copies the list element it reads.** `check(parts[3] == "01")` compiled to `check(parts[3].clone() == "01")`.
