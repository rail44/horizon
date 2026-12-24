//! The instructions files give (docs/agent-oikit-runtime-design.md,
//! "リポジトリの指示文"): the user's `~/.agents/AGENTS.md`, then a trusted
//! project's `AGENTS.md` at each level from its repository's top level down
//! to where the session works,
//! put together in that order into the system prompt's `agents_md`
//! section; and the files of the levels below, as a tool reaches them
//! ([`Nested`]).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use crate::context::{CHARS_PER_TOKEN, ObservedModel, Window};
use crate::prompting::Prompting;

mod nested;

pub(crate) use nested::Nested;

/// The name of the system prompt's section holding the instructions.
pub(crate) const SECTION: &str = "agents_md";

/// The file read at a project's level.
const NAME: &str = "AGENTS.md";
/// The user's file, under their home.
const USER_FILE: &str = ".agents/AGENTS.md";

/// The section's size when the window is not known, in characters.
const UNKNOWN_WINDOW_BUDGET: usize = 32 * 1024;
/// The share of the window the section may take, in hundredths.
const WINDOW_PERCENT: usize = 5;

/// A file of instructions: what it is called in the section, where it is,
/// and what it says.
struct File {
    label: String,
    path: PathBuf,
    text: String,
}

/// The project's file at `level`, named from `top`, its repository's top
/// level; `None` when it has none, or one that says nothing.
fn project_file(level: &Path, top: &Path) -> Option<File> {
    let path = level.join(NAME);
    let text = std::fs::read_to_string(&path).ok()?;
    if text.trim().is_empty() {
        return None;
    }
    let label = (path.strip_prefix(top).unwrap_or(&path))
        .display()
        .to_string();
    Some(File { label, path, text })
}

/// The files a session working in `root` reads, in the order they are put
/// together.
fn files(prompting: &Prompting, root: &Path) -> Vec<File> {
    let user = (prompting.home().into_iter()).filter_map(|home| {
        let path = home.join(USER_FILE);
        let text = std::fs::read_to_string(&path).ok()?;
        Some(File {
            label: format!("~/{USER_FILE}"),
            path,
            text,
        })
    });
    let levels = prompting.levels(root);
    // Named from the repository's top level, the section reads the same in
    // every checkout of it.
    let top = levels.last().cloned().unwrap_or_else(|| root.to_path_buf());
    let project = (levels.into_iter().rev()).filter_map(|level| project_file(&level, &top));
    (user.chain(project))
        .filter(|file| !file.text.trim().is_empty())
        .collect()
}

/// The `agents_md` section for a session working in `root`, within the
/// budget a window of `window` tokens gives; `None` when no file gives any.
pub(crate) fn section(prompting: &Prompting, root: &Path, window: Option<usize>) -> Option<String> {
    let files = files(prompting, root);
    if files.is_empty() {
        return None;
    }
    Some(put_together(
        String::from(
            "# Instructions\n\nWhat the user and this project's files ask of your work here. \
             A file nearer the working directory refines those above it.",
        ),
        &files,
        budget(window),
    ))
}

/// The characters instructions may take in a window of `window` tokens.
fn budget(window: Option<usize>) -> usize {
    (window.map(|tokens| tokens * CHARS_PER_TOKEN * WINDOW_PERCENT / 100))
        .unwrap_or(UNKNOWN_WINDOW_BUDGET)
}

/// `files` under their names after `text`, cut at `budget` characters with
/// where the rest is.
fn put_together(mut text: String, files: &[File], budget: usize) -> String {
    let mut left = budget;
    let mut unread = Vec::new();
    for file in files {
        let part = format!("\n\n## {}\n\n{}", file.label, file.text.trim_end());
        let size = part.chars().count();
        if !unread.is_empty() {
            unread.push(file.path.display().to_string());
            continue;
        }
        if size <= left {
            text.push_str(&part);
            left -= size;
            continue;
        }
        text.extend(part.chars().take(left));
        left = 0;
        unread.push(file.path.display().to_string());
    }
    if !unread.is_empty() {
        text.push_str(&format!(
            "\n\n[The instructions are cut here, at {budget} characters. Read the rest with \
             fs_read: {}.]",
            unread.join(", ")
        ));
    }
    text
}

#[cfg(test)]
mod tests;

/// The instructions of the levels where a session works, as a step: the
/// section of the system prompt [`section`] makes, read when the step is.
pub(crate) struct Repository {
    prompting: Arc<Prompting>,
    root: PathBuf,
    window: Arc<Window>,
    /// The window the section was rendered for, and the section.
    rendered: Mutex<Option<(Option<usize>, Option<String>)>>,
}

impl Repository {
    /// The step of a session working in `root`, whose window is found by
    /// `window`.
    pub(crate) fn read(prompting: Arc<Prompting>, root: &Path, window: Arc<Window>) -> Self {
        Self {
            prompting,
            root: root.to_path_buf(),
            window,
            rendered: Mutex::new(None),
        }
    }
}

#[async_trait::async_trait]
impl<S, E> oi_kit_agent::operation::Operation<S, E> for Repository
where
    S: ObservedModel + Send + Sync + 'static,
    E: Send + 'static,
{
    fn name(&self) -> &'static str {
        "repository_instructions"
    }

    async fn prompt_parts(
        &self,
        session: &S,
        _conversation: &oi_kit_provider_types::conversation::Conversation,
    ) -> anyhow::Result<Vec<(String, String)>> {
        let window = self
            .window
            .tokens_for_session(session.observed_model())
            .await;
        let rendered = {
            let mut cached = self.rendered.lock().unwrap_or_else(PoisonError::into_inner);
            match cached.as_ref() {
                Some((at, text)) if *at == window => text.clone(),
                _ => {
                    let text = section(&self.prompting, &self.root, window);
                    *cached = Some((window, text.clone()));
                    text
                }
            }
        };
        Ok((rendered.into_iter())
            .map(|text| (SECTION.to_string(), text))
            .collect())
    }
}
