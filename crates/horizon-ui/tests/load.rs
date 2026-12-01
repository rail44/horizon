//! What is read without the page waiting: read as what it is read from
//! changes, the latest read kept.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::task::{Poll, Waker};

use horizon_ui::{App, el, signal};

/// A read that comes when the test says: what it read, and who waits.
type Gate = (Option<String>, Option<Waker>);

/// Reads that come when the test says, by what they were read from.
#[derive(Clone, Default)]
struct Gates(Rc<RefCell<HashMap<u32, Gate>>>);

impl Gates {
    fn read(self, from: u32) -> impl std::future::Future<Output = String> + 'static {
        let gates = self;
        gates.0.borrow_mut().entry(from).or_default();
        std::future::poll_fn(move |context| {
            let mut gates = gates.0.borrow_mut();
            let gate = gates.get_mut(&from).unwrap();
            match gate.0.take() {
                Some(read) => Poll::Ready(read),
                None => {
                    gate.1 = Some(context.waker().clone());
                    Poll::Pending
                }
            }
        })
    }

    fn open(&self, from: u32, read: &str) {
        let mut gates = self.0.borrow_mut();
        let gate = gates.entry(from).or_default();
        gate.0 = Some(read.to_string());
        if let Some(waker) = gate.1.take() {
            waker.wake();
        }
    }
}

#[test]
fn a_load_keeps_the_latest_read_asked_for() {
    let gates = Gates::default();
    let (from, set_from) = signal(1u32);
    let mut found = None;
    let reading = gates.clone();
    let app = App::new(200, 100, "Test", "", || {
        let resource = from.load(move |from| reading.clone().read(from));
        found = Some(resource);
        el("div").text(move || resource.get().unwrap_or_default())
    });
    let resource = found.unwrap();
    app.resolve();
    assert_eq!(resource.get_untracked_for_test(), (None, true));

    gates.open(1, "one");
    app.run_effects();
    assert_eq!(
        resource.get_untracked_for_test(),
        (Some("one".into()), false)
    );

    // Asked for 2, then 3: 2 comes after 3 and is not kept; what was read
    // before stays until 3 comes.
    set_from.set(2);
    app.run_effects();
    set_from.set(3);
    app.run_effects();
    assert_eq!(
        resource.get_untracked_for_test(),
        (Some("one".into()), true)
    );
    gates.open(3, "three");
    app.run_effects();
    gates.open(2, "two");
    app.run_effects();
    assert_eq!(
        resource.get_untracked_for_test(),
        (Some("three".into()), false)
    );

    // Read again as asked.
    resource.refetch();
    app.run_effects();
    gates.open(3, "three again");
    app.run_effects();
    assert_eq!(
        resource.get_untracked_for_test(),
        (Some("three again".into()), false)
    );
}

trait Peek {
    fn get_untracked_for_test(&self) -> (Option<String>, bool);
}

impl Peek for horizon_ui::Resource<String> {
    fn get_untracked_for_test(&self) -> (Option<String>, bool) {
        horizon_ui::untrack(|| (self.get(), self.loading()))
    }
}
