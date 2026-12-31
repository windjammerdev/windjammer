### Improved
- **Interpreted matrix code runs 18 to 70 times faster.** Loops over `v[i][j]` and over flat lists, whose sums start as `let mut s = 0`, now run as machine code from the outermost loop in.
