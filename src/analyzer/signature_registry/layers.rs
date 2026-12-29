//! Access to the layer chain: iterating layers and detaching the shared ones.

use super::*;

impl SignatureRegistry {
    /// This registry, then each layer of its fallback chain.
    pub(super) fn layers(&self) -> impl Iterator<Item = &SignatureRegistry> {
        std::iter::successors(Some(self), |reg| reg.global_fallback.as_deref())
    }

    /// Drop the read-through to the shared global registry, keeping only this layer. A registry kept
    /// after its global has moved on must not pin the old global alive (one library-wide copy per file).
    pub fn detach_shared_layers(&mut self) {
        self.global_fallback = None;
    }
}
