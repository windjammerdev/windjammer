### Improved
- **Interpreted loops that call a small pure helper run as one piece of machine code.** A module function whose body is only `let`s and a result (`s += get(v, i)`) is now inlined into the hot loop that calls it by default, instead of only under a debug switch; output is unchanged and `WJ_JIT_INLINE_PURE=0` turns it off.
