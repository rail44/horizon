//! A surface: the view an agent wrote, as it is now, and what changes it.

use std::sync::Arc;

use serde_json::Value;

use crate::pointer;
use crate::validate::{self, Components, Refusal};

/// Where an agent asks for a surface to be shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Place {
    /// In the conversation, where it was asked for.
    #[default]
    Conversation,
    /// There, and in a pane beside it.
    Pane,
}

/// A surface an agent asks to show: a new one, in place of one of the same
/// name.
#[derive(Clone, Debug, PartialEq)]
pub struct Show {
    /// What the agent knows it by.
    pub surface: String,
    pub title: Option<String>,
    pub place: Place,
    pub components: Arc<Components>,
    pub data: Value,
}

/// A change of a surface shown before.
#[derive(Clone, Debug, PartialEq)]
pub struct Update {
    pub surface: String,
    /// The components written over those there, or beside them.
    pub components: Vec<Value>,
    /// What the data is to hold, and where: null for nothing.
    pub data: Vec<(String, Value)>,
}

impl Update {
    /// `before`, a surface's components, as this changes them.
    pub fn components_over(
        &self,
        before: &Arc<Components>,
    ) -> Result<Arc<Components>, Vec<Refusal>> {
        match self.components.is_empty() {
            true => Ok(before.clone()),
            false => validate::merged(before, &self.components).map(Arc::new),
        }
    }

    /// Changes `data`, a surface's, as this says; what cannot be done is
    /// said, and the rest is done.
    pub fn change(&self, data: &mut Value) -> Result<(), Vec<Refusal>> {
        let mut refusals = Vec::new();
        for (index, (path, value)) in self.data.iter().enumerate() {
            let at = pointer::resolved(path, "/");
            if value.is_null() {
                pointer::remove(data, &at);
            } else if let Err(message) = pointer::set(data, &at, value.clone()) {
                refusals.push(Refusal {
                    path: format!("/data/{index}"),
                    message,
                });
            }
        }
        match refusals.is_empty() {
            true => Ok(()),
            false => Err(refusals),
        }
    }
}
