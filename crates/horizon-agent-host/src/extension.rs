//! What a host's composer adds to the agent without the host naming it:
//! roles, skills and tools, what starts sessions on its own and where
//! their answers go. Horizon's guidance (`horizon-agent-acp`'s) adds prompt
//! sections; nothing starts sessions or takes answers any more (board
//! #117: the board and the wiki are the agent's clients).

use std::sync::Arc;

use horizon_agent::packages::{Packages, PackagesBuilder};

use crate::outbox::{ReplySink, TriggerSource};

/// One addition to the host. Every method has a default that adds nothing.
pub trait Extension: Send + Sync + 'static {
    /// Adds roles, skills and tools to every session.
    fn packages(&self, packages: PackagesBuilder) -> PackagesBuilder {
        packages
    }

    /// What starts sessions on its own, driven by the outbox.
    fn trigger_sources(&self) -> Vec<Box<dyn TriggerSource>> {
        Vec::new()
    }

    /// Where answers addressed by this extension's inputs are delivered.
    fn reply_sinks(&self) -> Vec<Arc<dyn ReplySink>> {
        Vec::new()
    }
}

/// The extensions a host is composed with, in order.
#[derive(Clone, Default)]
pub struct Extensions(Vec<Arc<dyn Extension>>);

impl Extensions {
    pub fn new(extensions: Vec<Arc<dyn Extension>>) -> Self {
        Self(extensions)
    }

    /// The roles, skills and tools every extension adds.
    pub fn packages(&self) -> Packages {
        self.0
            .iter()
            .fold(Packages::builder(), |packages, extension| {
                extension.packages(packages)
            })
            .build()
    }

    pub fn trigger_sources(&self) -> Vec<Box<dyn TriggerSource>> {
        self.0
            .iter()
            .flat_map(|extension| extension.trigger_sources())
            .collect()
    }

    pub fn reply_sinks(&self) -> Vec<Arc<dyn ReplySink>> {
        self.0
            .iter()
            .flat_map(|extension| extension.reply_sinks())
            .collect()
    }
}
