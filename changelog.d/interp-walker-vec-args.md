### Improved
- **The tree-walking interpreter no longer rebuilds a vector on every call.** A local vector of untyped number literals passed to a `Vec<f64>` or `Vec<iN>` parameter that the callee only reads is given the declared element type once; before, each call copied the whole vector.
