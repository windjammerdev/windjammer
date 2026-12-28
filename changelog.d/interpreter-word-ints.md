### Improved
- **The interpreter runs `usize` and `u64` arithmetic on its fast integer path.** Loops that count with a `usize`, index a list or build strings from lengths used to box every such number; a string-building loop now takes about a third less time. Results, overflow panics and out-of-range panics are unchanged.
