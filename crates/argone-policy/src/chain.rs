//! The modules behind a request, in the order they first received it.

use crate::module::Identity;

/// A request starts with one module and can pass through others.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chain {
    modules: Vec<Identity>,
}

impl Chain {
    /// Begin with the module that started the work.
    pub fn begin(module: &Identity) -> Self {
        Self {
            modules: vec![module.clone()],
        }
    }

    /// Give the receiver its own chain, leaving the sender's unchanged.
    /// Each distinct pair of module ID and owner appears only once.
    #[must_use]
    pub fn pass_to(&self, module: &Identity) -> Self {
        let mut next = self.clone();
        if !self.modules.contains(module) {
            next.modules.push(module.clone());
        }
        next
    }

    /// The identities to check, starting with the original caller.
    pub fn modules(&self) -> &[Identity] {
        &self.modules
    }
}
