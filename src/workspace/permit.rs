//! Whether an extension may reach outside the page (`crate::permits`),
//! asked of its person over the workspace: one question at a time, in the
//! order they came, each answered by permitting or refusing. A question
//! another list took the place of is asked again when that list leaves.

use std::rc::Rc;
use std::sync::Arc;

use horizon_components::{AlertDialog, Dialog};
use horizon_ui::{Callback, Component, El, effect, el};

use super::{Modal, Shell, styles};
use crate::extension::Extension;
use crate::permits::{Reach, Standing};
use crate::plugin_host::{PermitAsks, Permitted};

/// A reach its person has not answered for.
pub(super) struct Asking {
    id: u64,
    /// The extension's name, and what it is called.
    extension: &'static str,
    title: String,
    declared: crate::permits::Declared,
    reach: Reach,
    answer: Permitted,
}

impl Shell {
    /// What this shell permits `extension`, and how its person is asked.
    pub(super) fn permit_asks(&self, extension: &Arc<Extension>) -> PermitAsks {
        let shell = *self;
        let (name, title) = (extension.name, extension.title.clone());
        let declared = extension.reaches().clone();
        let said = declared.clone();
        PermitAsks {
            extension: name.to_string(),
            declared,
            permits: self.kept().permits.clone(),
            fetcher: self.kept().fetcher.clone(),
            ask: Rc::new(move |reach, answer| {
                let kept = shell.kept();
                let id = kept.permit_asked.get() + 1;
                kept.permit_asked.set(id);
                kept.permit_asking.borrow_mut().push_back(Asking {
                    id,
                    extension: name,
                    title: title.clone(),
                    declared: said.clone(),
                    reach,
                    answer,
                });
                shell.ask_next_permit();
            }),
        }
    }

    /// Asks the question that has waited longest, where nothing is over
    /// the workspace.
    fn ask_next_permit(&self) {
        if self.modal.get_untracked().is_some() {
            return;
        }
        let next = self
            .kept()
            .permit_asking
            .borrow()
            .front()
            .map(|next| next.id);
        if let Some(id) = next {
            self.open(Modal::Permit(id));
        }
    }

    /// The person's answer to the question `id`.
    fn answer_permit(&self, id: u64, permitted: bool) {
        let kept = self.kept();
        let asked = {
            let mut asking = kept.permit_asking.borrow_mut();
            let at = asking.iter().position(|asking| asking.id == id);
            at.and_then(|at| asking.remove(at))
        };
        if let Some(asked) = asked {
            self.answered(asked, permitted);
        }
        self.set_modal.set(None);
        self.focus_active();
        self.ask_next_permit();
    }

    /// The question `asked` answered, and with it the questions of the same
    /// reach asked for meanwhile (the same host or program, of the same
    /// extension): each is asked once. Permitted, it is kept and written to
    /// the configuration, and what it permits now is answered too;
    /// refused, it is not kept, and is asked again when the extension
    /// reaches for it again.
    fn answered(&self, asked: Asking, permitted: bool) {
        let kept = self.kept();
        let answer = match permitted {
            true => {
                // (Not written, it is permitted while this shell runs.)
                if let Err(error) = kept.permits.permit(asked.extension, &asked.reach) {
                    eprintln!("horizon: a permission was not written: {error}");
                }
                self.set_permits_changed.update(|changed| *changed += 1);
                Ok(())
            }
            false => Err(format!("{} was refused", asked.reach.named())),
        };
        let (now, waiting): (Vec<_>, Vec<_>) = {
            let mut asking = kept.permit_asking.borrow_mut();
            asking.drain(..).partition(|asking| match permitted {
                true => {
                    let standing =
                        (kept.permits).standing(asking.extension, &asking.declared, &asking.reach);
                    standing == Standing::Permitted
                }
                false => {
                    asking.extension == asked.extension && asked.reach.answered_with(&asking.reach)
                }
            })
        };
        kept.permit_asking.borrow_mut().extend(waiting);
        for answered in std::iter::once(asked).chain(now) {
            let _ = answered.answer.send(answer.clone());
        }
    }

    /// Refuses what `extension` asks and its person has not answered: it is
    /// being stopped.
    pub(super) fn refuse_permits_of(&self, extension: &str) {
        let kept = self.kept();
        let (gone, stay) = (kept.permit_asking.take().into_iter())
            .partition::<Vec<_>, _>(|asking| asking.extension == extension);
        kept.permit_asking.borrow_mut().extend(stay);
        let shown = |id| self.modal.get_untracked() == Some(Modal::Permit(id));
        if gone.iter().any(|asking| shown(asking.id)) {
            self.set_modal.set(None);
        }
        for asked in gone {
            let _ = (asked.answer).send(Err(format!("`{extension}` is disabled")));
        }
    }

    /// Asks what waits whenever what was over the workspace has left.
    pub(super) fn follow_permits(&self) {
        let shell = *self;
        effect(move |_| {
            if shell.modal.get().is_none() {
                shell.ask_next_permit();
            }
        });
    }
}

/// The question `id`.
pub(super) fn view(shell: Shell, id: u64) -> El {
    let kept = shell.kept();
    let asking = kept.permit_asking.borrow();
    let Some(asked) = asking.iter().find(|asking| asking.id == id) else {
        return el("div");
    };
    let named = asked.reach.named();
    let (title, description) = match &asked.reach {
        Reach::Fetch { url, .. } => (
            format!("Let “{}” fetch from {named}?", asked.title),
            format!("It asks for {url}. Permitted, the host is kept in the configuration."),
        ),
        Reach::Start { command } => {
            // The program by its file's name; where it is, said once: in
            // the command where that names a directory, else after it.
            let path = std::path::Path::new(named);
            let short = (path.file_name()).map_or(named.into(), |name| name.to_string_lossy());
            let file = match asked.reach.program() {
                Some(file) if file != path => format!(" {short} is {}.", file.display()),
                Some(_) => String::new(),
                None => format!(" No file of {short} was found."),
            };
            (
                format!("Let “{}” start {short}?", asked.title),
                format!(
                    "It runs `{}`.{file} Permitted, the program is kept in the configuration.",
                    command.join(" ")
                ),
            )
        }
    };
    let alert = AlertDialog {
        title: title.into(),
        description: description.into(),
        action: "Permit".into(),
        action_key: Some("y".to_string()),
        cancel: "Refuse".into(),
        danger: false,
        on_action: Callback::new(move |()| shell.answer_permit(id, true)),
        on_cancel: Callback::new(move |()| shell.answer_permit(id, false)),
    };
    Dialog {
        content: alert.view(),
        on_dismiss: Callback::new(move |()| shell.answer_permit(id, false)),
    }
    .class(styles::OVER_WORKSPACE)
}
