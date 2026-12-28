### Improved
- **Interpreted loops over 32-bit floats run 5 to 10 times faster.** A `Vec` of structs with `f32` fields is kept as packed rows, `f32` arithmetic uses 32-bit machine registers, and a loop that calls a small updating function on its vectors runs that function's machine code in place. Results are unchanged bit for bit.
