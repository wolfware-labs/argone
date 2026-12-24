//! The modules behind a request, in the order they first received it.

/// A request starts with one module and can pass through others.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chain {
    modules: Vec<String>,
}

impl Chain {
    /// Begin with the module that started the work.
    pub fn begin(module: &str) -> Self {
        Self {
            modules: vec![module.to_owned()],
        }
    }

    /// Give the receiver its own chain, leaving the sender's unchanged.
    /// Module IDs match exactly and each appears only once.
    #[must_use]
    pub fn pass_to(&self, module: &str) -> Self {
        let mut next = self.clone();
        if !self.modules.iter().any(|id| id == module) {
            next.modules.push(module.to_owned());
        }
        next
    }

    /// The module IDs to check, starting with the original caller.
    pub fn modules(&self) -> &[String] {
        &self.modules
    }
}
