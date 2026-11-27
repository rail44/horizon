//! What a host's composer adds to the agent without the host naming it:
//! prompt sections, roles and skills. Horizon's guidance
//! (`horizon-agent-acp`'s) adds prompt sections. What works with the
//! agent from outside it -- the board, the wiki -- is its client (board
//! #117).

use std::sync::Arc;

use horizon_agent::packages::{Packages, PackagesBuilder};

/// One addition to the host.
pub trait Extension: Send + Sync + 'static {
    /// Adds prompt sections, roles and skills to every session.
    fn packages(&self, packages: PackagesBuilder) -> PackagesBuilder {
        packages
    }
}

/// The extensions a host is composed with, in order.
#[derive(Clone, Default)]
pub struct Extensions(Vec<Arc<dyn Extension>>);

impl Extensions {
    pub fn new(extensions: Vec<Arc<dyn Extension>>) -> Self {
        Self(extensions)
    }

    /// The prompt sections, roles and skills every extension adds.
    pub fn packages(&self) -> Packages {
        self.0
            .iter()
            .fold(Packages::builder(), |packages, extension| {
                extension.packages(packages)
            })
            .build()
    }
}
