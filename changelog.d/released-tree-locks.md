### Fixed
- **A target tree is free as soon as its build lets go of it.** A process that another thread was starting could keep the lock for a moment, and `wj clean` or a prune then skipped the tree.
