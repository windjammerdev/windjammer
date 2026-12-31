### Improved
- **`wj check` is faster and uses less memory on large programs.** The analysis of each file was looked up by a key that held the text of every file of the program, and that text was hashed again for each file. The text of a file is now hashed once: checking a program of 687 files takes 37 s instead of 46 s and uses 28% less memory.
