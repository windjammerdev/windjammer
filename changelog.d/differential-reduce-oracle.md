### Added
- **Differential shrinking.** `wj reduce --oracle engines-disagree` shrinks a program while the interpreter and the compiled build still disagree on stdout, exit status or panic presence; a candidate that either engine cannot build is discarded.
