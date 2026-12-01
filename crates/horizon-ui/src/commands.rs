//! The commands a view declares, each with what carries it out: what the
//! palette, a key binding and the command line find on the elements the
//! focus is in, as the bar finds their keys (`keys`). The element keeps
//! them in an attribute ([`ATTRIBUTE`]), so the shell reads a plugin's
//! view's commands out of the document as it reads its own; what carries
//! one out is kept here, by the element, for as long as what declared it
//! lasts.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use blitz_traits::node_id::NodeId;

use crate::El;

/// The attribute an element keeps its commands in: a line a command, its
/// name, its title, what it does and whether it is destructive (`1`) or
/// not (`0`), a tab between them.
pub const ATTRIBUTE: &str = "data-commands";

type Run = Rc<dyn Fn()>;

/// What a command is carried out under: the owner of the view that
/// declares it, so that what it makes goes with that view.
type Under = Option<reactive_graph::owner::Owner>;

/// What an element's commands are carried out under, and what carries
/// each out by its name.
type Declaring = (Under, Vec<(String, Run)>);

/// A command a view declares: its name (kebab-case, what a key binding
/// and the command line name it by), its title and what it does, as the
/// palette lists it, and what carries it out. It takes nothing.
pub struct Command {
    declared: Declared,
    run: Run,
}

impl Command {
    pub fn new(name: &str, title: &str, run: impl Fn() + 'static) -> Self {
        Self {
            declared: Declared {
                name: name.to_string(),
                title: title.to_string(),
                description: String::new(),
                destructive: false,
            },
            run: Rc::new(run),
        }
    }

    /// What it does, in a sentence, as the palette says it under its title.
    pub fn description(mut self, description: &str) -> Self {
        self.declared.description = description.to_string();
        self
    }

    /// It ends or takes away something.
    pub fn destructive(mut self) -> Self {
        self.declared.destructive = true;
        self
    }
}

/// A command as an element's attribute says it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Declared {
    pub name: String,
    pub title: String,
    pub description: String,
    pub destructive: bool,
}

/// `commands` as [`ATTRIBUTE`] keeps them.
pub fn written(commands: &[Declared]) -> String {
    (commands.iter())
        .map(|command| {
            let destructive = if command.destructive { "1" } else { "0" };
            // (A tab or a line in what is said would be read as the next.)
            let said = |text: &str| text.replace(['\t', '\n'], " ");
            format!(
                "{}\t{}\t{}\t{destructive}",
                said(&command.name),
                said(&command.title),
                said(&command.description)
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The commands an element keeps in [`ATTRIBUTE`], in their order.
pub fn declared(attribute: &str) -> Vec<Declared> {
    (attribute.lines())
        .filter_map(|line| {
            let mut fields = line.split('\t');
            Some(Declared {
                name: fields.next()?.to_string(),
                title: fields.next()?.to_string(),
                description: fields.next()?.to_string(),
                destructive: fields.next()? == "1",
            })
        })
        .collect()
}

thread_local! {
    /// What carries out each element's commands, by their names.
    static RUNS: RefCell<HashMap<NodeId, Declaring>> = RefCell::default();
}

/// Carries out the command `name` that `element` declares: `false` where
/// it declares none of that name.
pub fn run(element: El, name: &str) -> bool {
    let found = RUNS.with_borrow(|runs| {
        let (under, runs) = runs.get(&element.0)?;
        let run = (runs.iter()).find(|(named, _)| named == name)?.1.clone();
        Some((under.clone(), run))
    });
    let Some((under, run)) = found else {
        return false;
    };
    match under {
        Some(owner) => owner.with(|| run()),
        None => run(),
    }
    true
}

impl El {
    /// The commands of the view this element is of, while the focus is in
    /// it (or, the focus elsewhere, of the view whose first element with
    /// commands it is). Once an element.
    pub fn commands(self, commands: Vec<Command>) -> Self {
        let declared: Vec<Declared> = (commands.iter())
            .map(|command| command.declared.clone())
            .collect();
        let runs = (commands.into_iter())
            .map(|command| (command.declared.name, command.run))
            .collect();
        let node = self.0;
        let under = reactive_graph::owner::Owner::current();
        RUNS.with_borrow_mut(|kept| kept.insert(node, (under, runs)));
        crate::on_cleanup(move || {
            RUNS.with_borrow_mut(|kept| kept.remove(&node));
        });
        self.attr(ATTRIBUTE, written(&declared))
    }
}

#[cfg(test)]
mod tests {
    use super::{Declared, declared, written};

    #[test]
    fn an_elements_commands_are_read_back_as_they_were_declared() {
        let commands = [
            Declared {
                name: "back".into(),
                title: "Back".into(),
                description: "Go back\tto where a link was followed from.".into(),
                destructive: false,
            },
            Declared {
                name: "terminate".into(),
                title: "Terminate".into(),
                description: String::new(),
                destructive: true,
            },
        ];
        let read = declared(&written(&commands));
        assert_eq!(
            read[0].description,
            "Go back to where a link was followed from."
        );
        assert_eq!(read[1], commands[1]);
    }
}
