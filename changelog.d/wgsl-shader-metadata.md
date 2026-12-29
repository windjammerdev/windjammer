### Fixed
- **Shader metadata reads a binding's kind from its declaration.** A storage buffer called `uniform_grid` was reported as a uniform buffer, `var<storage>` was left out, and `@workgroup_size(8)` was read as no size.
