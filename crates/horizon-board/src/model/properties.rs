//! The board's fold and its tree order, over generated boards.

use ephyra::{Arbitrary, Gen, gens};

use super::*;

/// A task of a board of `count`: its parent, which may be itself, another
/// task, or one that is not on the board, and its rank. Ranks are few, so
/// that siblings share them.
#[derive(Clone, Debug, PartialEq, ephyra::Arbitrary)]
struct Task {
    #[ephyra(gen = gens::option(gens::int(1u64..=9)))]
    parent: Option<u64>,
    #[ephyra(gen = gens::pick_from(vec!['a', 'b', 'c']))]
    rank: char,
}

/// The tasks, numbered from 1 in the order given.
fn board(tasks: &[Task]) -> Vec<Item> {
    (tasks.iter().zip(1u64..))
        .map(|(task, id)| Item {
            id,
            parent: task.parent,
            rank: task.rank.to_string(),
            ..Item::default()
        })
        .collect()
}

fn tasks() -> impl Gen<Value = Vec<Task>> {
    gens::vec(Task::arbitrary()).len(0..=8)
}

/// Every task once; a task below the top is a child of the task it is
/// listed under; a task whose parent is not on the board is at the top;
/// a task under its parent unless its parent's line loops; the children of
/// one parent, and the tasks at the top before any loop, in rank order,
/// ties as given.
#[ephyra::test(gen = tasks(), tests = 5_000)]
fn the_tree_lists_each_task_under_its_parent_in_rank_order(tasks: Vec<Task>) -> Result<(), String> {
    let items = board(&tasks);
    let order: Vec<(u64, usize)> = (tree_order(&items, false).into_iter())
        .map(|(item, depth)| (item.id, depth))
        .collect();
    let failure = |what: &str| Err(format!("{what}: {order:?} of {tasks:?}"));
    let mut listed: Vec<u64> = order.iter().map(|(id, _)| *id).collect();
    listed.sort_unstable();
    if listed != (1..=items.len() as u64).collect::<Vec<_>>() {
        return failure("not every task once");
    }
    let item = |id: u64| &items[id as usize - 1];
    let on_board = |id: Option<u64>| id.is_some_and(|id| id >= 1 && id <= items.len() as u64);
    // Whether `id`'s line of parents comes back round.
    let loops = |id: u64| {
        let mut at = id;
        for _ in 0..=items.len() {
            match item(at).parent.filter(|parent| on_board(Some(*parent))) {
                Some(parent) => at = parent,
                None => return false,
            }
        }
        true
    };
    for (at, &(id, depth)) in order.iter().enumerate() {
        if depth == 0 {
            if !loops(id) && on_board(item(id).parent) {
                return failure("a task with its parent on the board at the top");
            }
            continue;
        }
        let above = order[..at].iter().rev().find(|(_, d)| *d == depth - 1);
        if above.map(|(parent, _)| Some(*parent)) != Some(item(id).parent) {
            return failure("a task not under its parent");
        }
    }
    // Siblings: the tasks listed one level under the same task, and the
    // tasks at the top whose line does not loop.
    let mut groups: HashMap<Option<u64>, Vec<u64>> = HashMap::new();
    for (at, &(id, depth)) in order.iter().enumerate() {
        let under = match depth {
            0 if loops(id) => continue,
            0 => None,
            _ => order[..at]
                .iter()
                .rev()
                .find(|(_, d)| *d == depth - 1)
                .map(|(p, _)| *p),
        };
        groups.entry(under).or_default().push(id);
    }
    for siblings in groups.values() {
        let in_order = siblings.windows(2).all(|pair| {
            let (a, b) = (item(pair[0]), item(pair[1]));
            a.rank < b.rank || (a.rank == b.rank && a.id < b.id)
        });
        if !in_order {
            return failure("siblings out of rank order");
        }
    }
    Ok(())
}

/// The top level is the tasks with no parent, in rank order, ties as
/// given; a task whose parent is not on the board is not one of them.
#[ephyra::test(gen = tasks(), tests = 5_000)]
fn the_top_level_is_the_tasks_with_no_parent_in_rank_order(tasks: Vec<Task>) -> Result<(), String> {
    let items = board(&tasks);
    let top: Vec<u64> = (tree_order(&items, true).into_iter())
        .map(|(item, depth)| {
            assert_eq!(depth, 0);
            item.id
        })
        .collect();
    let mut expected: Vec<&Item> = items.iter().filter(|item| item.parent.is_none()).collect();
    expected.sort_by(|a, b| a.rank.cmp(&b.rank));
    let expected: Vec<u64> = expected.iter().map(|item| item.id).collect();
    match top == expected {
        true => Ok(()),
        false => Err(format!("{top:?}, not {expected:?}")),
    }
}

/// What happens on a board: a task stored or imported whole, or a
/// message added to one.
#[derive(Clone, Debug, PartialEq, ephyra::Arbitrary)]
enum Happened {
    Stored {
        #[ephyra(gen = gens::int(1u64..=3))]
        id: u64,
        imported: bool,
        #[ephyra(gen = gens::int(0u8..=2))]
        messages: u8,
    },
    Message {
        #[ephyra(gen = gens::int(1u64..=3))]
        id: u64,
    },
}

/// A task is as it was last stored, with the messages added since, in
/// order; a message to a task not stored yet is lost, and a task never
/// stored is not on the board.
#[ephyra::test(gen = gens::vec(Happened::arbitrary()).len(0..=12), tests = 5_000)]
fn a_task_is_as_last_stored_with_the_messages_added_since(
    happened: Vec<Happened>,
) -> Result<(), String> {
    let mut envelopes = Vec::new();
    let mut expected: HashMap<u64, Item> = HashMap::new();
    for (at, happening) in happened.iter().enumerate() {
        let message = |id: u64| Comment {
            id: format!("m{at}-{id}"),
            author: "a".into(),
            text: format!("{at}"),
            at: None,
            source: None,
        };
        let event = match *happening {
            Happened::Stored {
                id,
                imported,
                messages,
            } => {
                let item = Item {
                    id,
                    title: format!("{at}"),
                    comments: (0..u64::from(messages)).map(message).collect(),
                    ..Item::default()
                };
                expected.insert(id, item.clone());
                match imported {
                    true => BoardEvent::ImportedItem { id, item },
                    false => BoardEvent::ItemStored { id, item },
                }
            }
            Happened::Message { id } => {
                let message = message(99);
                if let Some(item) = expected.get_mut(&id) {
                    item.comments.push(message.clone());
                }
                BoardEvent::MessageAdded { id, message }
            }
        };
        envelopes.push(Envelope {
            schema: "board".into(),
            version: 1,
            at: at as u64,
            event,
        });
    }
    let folded = fold(&envelopes);
    match folded == expected {
        true => Ok(()),
        false => Err(format!("{folded:?}, not {expected:?}")),
    }
}

/// A message advances the read position when it comes after the one read
/// so far in the task's conversation; with no position, or one the
/// conversation does not have, it is unread, so any message of it
/// advances; a message the conversation does not have never does.
#[ephyra::test(
    gen = (gens::int(0usize..=4), gens::option(gens::int(0usize..=5)), gens::int(0usize..=5)),
    tests = 5_000
)]
fn a_read_advances_only_past_what_was_read(
    input: (usize, Option<usize>, usize),
) -> Result<(), String> {
    let (length, current, next) = input;
    let item = Item {
        comments: (0..length)
            .map(|at| Comment {
                id: format!("m{at}"),
                author: "a".into(),
                text: String::new(),
                at: None,
                source: None,
            })
            .collect(),
        ..Item::default()
    };
    let current_id = current.map(|at| format!("m{at}"));
    let advances = read_position_advances(&item, current_id.as_deref(), &format!("m{next}"));
    let read_through = current.filter(|at| *at < length);
    let expected = next < length && read_through.is_none_or(|at| next > at);
    match advances == expected {
        true => Ok(()),
        false => Err(format!("{advances}, not {expected}")),
    }
}
