//! A flow (`docs/task-workflow-design.md`): the sessions that take part
//! and a graph of steps, each a prompt asked of one of them, with where
//! the flow goes once the step's turn has ended.
//!
//! [`Definition`] is a flow as it is written, read from TOML or JSON and
//! checked before anything is started. [`Flow`] is one being carried
//! out: it is what its [`Record`]s fold into, and it says what is to be
//! done next ([`Flow::next`]). What does it -- starting the sessions,
//! sending the prompts, asking a decision model how a turn ended -- is
//! not here (`plugins/flows`).

mod definition;
mod flow;

pub use definition::{Declared, Definition, Outcome, Session, Step, declared_from_toml};
pub use flow::{
    ASKS, By, DONE, Do, Flow, Notice, Place, Question, Record, Routed, UNEXPECTED, Why,
};
