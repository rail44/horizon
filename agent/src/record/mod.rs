//! A session's record (docs/agent-oikit-runtime-design.md, "記録"): one
//! append-only JSONL file per session, shaped like pi's session file. The
//! first line is the header; every later line is an entry with an `id`, the
//! `parentId` of the entry it follows on its branch, and a `type` of the
//! core's own. The leaf is the file's last entry.

mod fold;

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use oi_kit_provider_types::conversation::message::Message;
use oi_kit_provider_types::conversation::token_usage::ProviderUsage;
use serde::{Deserialize, Serialize};

pub(crate) use fold::{Folded, fold};

/// The version of this record's shape.
pub(crate) const VERSION: u32 = 1;
/// The oi-kit release whose `Message` the entries hold.
pub(crate) const OI_KIT: &str = "0.1.0-alpha.16";

/// The first line of a session's file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename = "session", rename_all = "camelCase")]
pub(crate) struct Header {
    pub(crate) version: u32,
    pub(crate) id: String,
    pub(crate) timestamp: u64,
    pub(crate) cwd: PathBuf,
    pub(crate) oi_kit: String,
    /// The session that started this one with `task`, and its role; none
    /// for a session a person started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) task: Option<Task>,
}

/// What a session another one started with `task` is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Task {
    pub(crate) parent: String,
    pub(crate) role: String,
}

/// One entry after the header.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Line {
    pub(crate) id: String,
    pub(crate) parent_id: Option<String>,
    pub(crate) timestamp: u64,
    #[serde(flatten)]
    pub(crate) entry: Entry,
}

/// How far into a record [`Record::title`] reads, in bytes.
const TITLE_REACH: u64 = 256 * 1024;

/// What an entry is: the types the core gives a meaning.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub(crate) enum Entry {
    /// One oi-kit message (`ConversationEffect::AppendMessage`).
    Message { message: Message },
    /// A change to an earlier message, named by its oi-kit message id.
    MessageEdit {
        target_id: String,
        edit: MessageEdit,
    },
    /// The whole conversation, as `ConversationEffect::ReplaceConversation`
    /// gives it.
    Replace { conversation: Vec<Message> },
    /// The system prompt's sections, by name, in order: a text sets one, a
    /// `null` removes it. The first one has every section.
    Prompt { sections: Vec<Section> },
    /// What one request used.
    Usage { usage: Box<ProviderUsage> },
    /// The model the session runs on from here: a `[[providers]]` entry's
    /// name and a model id.
    ModelChange { provider: String, model: String },
    /// The reasoning effort the session runs with from here (`off`, `low`,
    /// `medium`, `high`, `max`).
    ThinkingLevelChange { level: String },
    /// A config option of the agent's own mechanisms set to `value` from
    /// here (`mode`, `continuation`).
    OptionChange {
        config_id: String,
        value: serde_json::Value,
    },
    /// What the approval judge decided of a call.
    JudgeVerdict { verdict: crate::judge::Verdict },
    /// What the turn-continuation check decided at the end of a reply.
    ContinuationVerdict {
        verdict: crate::continuation::Verdict,
    },
    /// The session's title, and what gave it.
    Title { title: String, by: TitleBy },
    /// A background job started: its id, its command, and the file its
    /// output goes to.
    JobStarted {
        job: String,
        command: String,
        log: String,
    },
    /// A background job ended.
    JobEnded { job: String },
    /// A child `task` started runs: its session's id, and what it is for.
    TaskStarted { task: String, description: String },
    /// A child `task` started ended.
    TaskEnded { task: String },
}

/// What gave a session its title.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TitleBy {
    /// A model, from the first request.
    Model,
    /// The `task` call that started the session: its description.
    Task,
}

/// One named part of the system prompt in a `prompt` entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Section {
    pub(crate) name: String,
    pub(crate) text: Option<String>,
}

/// The change a `message_edit` makes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub(crate) enum MessageEdit {
    /// `ConversationEffect::SetMessageVisibility`.
    Visibility {
        user_visible: bool,
        agent_visible: bool,
    },
    /// `ConversationEffect::SetMessageOperationNote`.
    Note {
        operation: String,
        key: String,
        value: serde_json::Value,
    },
    /// `ConversationEffect::PatchToolRequestMeta`, for the tool request of
    /// this id in the target message.
    ToolMeta {
        tool_call_id: String,
        patch: serde_json::Value,
    },
    /// The tool results of the target message are hidden from the model,
    /// which is sent, at their place, the text given for each instead, by
    /// its tool call's id. The person still sees them.
    Cleared {
        placeholders: BTreeMap<String, String>,
    },
}

/// A session's file. Clones share the leaf the next entry follows, so every
/// writer of one session goes through one `Record` and its clones.
#[derive(Clone, Debug)]
pub(crate) struct Record {
    path: PathBuf,
    /// The leaf once read: `None` until then.
    leaf: Arc<Mutex<Option<Option<String>>>>,
}

impl Record {
    /// The file of session `id` in `dir`.
    pub(crate) fn at(dir: &Path, id: &str) -> Self {
        Self {
            path: dir.join(format!("{id}.jsonl")),
            leaf: Arc::default(),
        }
    }

    /// Starts session `id`'s file in `dir`, with its header.
    pub(crate) fn create(dir: &Path, id: &str, cwd: &Path) -> Result<Self> {
        Self::create_with(dir, id, cwd, None)
    }

    /// Starts session `id`'s file in `dir`, with its header; `task` says
    /// which session started it, when one did.
    pub(crate) fn create_with(
        dir: &Path,
        id: &str,
        cwd: &Path,
        task: Option<Task>,
    ) -> Result<Self> {
        std::fs::create_dir_all(dir)
            .with_context(|| format!("create the sessions directory {}", dir.display()))?;
        let record = Self::at(dir, id);
        let header = Header {
            version: VERSION,
            id: id.to_string(),
            timestamp: now_ms(),
            cwd: cwd.to_path_buf(),
            oi_kit: OI_KIT.to_string(),
            task,
        };
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&record.path)
            .with_context(|| format!("create {}", record.path.display()))?;
        writeln!(file, "{}", serde_json::to_string(&header)?)?;
        file.sync_data()?;
        Ok(record)
    }

    pub(crate) fn exists(&self) -> bool {
        self.path.is_file()
    }

    /// The header, read from the file's first line.
    pub(crate) fn header(&self) -> Result<Header> {
        let file =
            File::open(&self.path).with_context(|| format!("open {}", self.path.display()))?;
        let mut first = String::new();
        BufReader::new(file).read_line(&mut first)?;
        let header: Header = serde_json::from_str(first.trim_end())
            .with_context(|| format!("read the header of {}", self.path.display()))?;
        if header.version != VERSION {
            bail!(
                "{} is version {} of the record; this agent reads {VERSION}",
                self.path.display(),
                header.version
            );
        }
        Ok(header)
    }

    /// The entries after the header, in the file's order. A line that does
    /// not read (a type this agent does not know, a last line a crash cut
    /// short) is left out.
    pub(crate) fn lines(&self) -> Result<Vec<Line>> {
        let file =
            File::open(&self.path).with_context(|| format!("open {}", self.path.display()))?;
        let mut lines = Vec::new();
        for (number, text) in BufReader::new(file).lines().enumerate().skip(1) {
            let text = text?;
            match serde_json::from_str::<Line>(&text) {
                Ok(line) => lines.push(line),
                Err(error) => eprintln!(
                    "horizon-agent: {} line {} left out: {error}",
                    self.path.display(),
                    number + 1
                ),
            }
        }
        Ok(lines)
    }

    /// The title given last within the record's first [`TITLE_REACH`]
    /// bytes, where the one made from the first request is; a cheap read
    /// for a listing of every session.
    pub(crate) fn title(&self) -> Option<String> {
        let file = File::open(&self.path).ok()?;
        let reach = std::io::Read::take(file, TITLE_REACH);
        let mut title = None;
        for text in BufReader::new(reach).lines().skip(1).map_while(Result::ok) {
            if !text.contains("\"type\":\"title\"") {
                continue;
            }
            if let Ok(Line {
                entry: Entry::Title { title: given, .. },
                ..
            }) = serde_json::from_str(&text)
            {
                title = Some(given);
            }
        }
        title
    }

    /// Appends `entries` after the leaf, each after the one before, in one
    /// write; the new leaf.
    pub(crate) fn append(
        &self,
        entries: impl IntoIterator<Item = Entry>,
    ) -> Result<Option<String>> {
        let mut held = self.leaf.lock().unwrap_or_else(PoisonError::into_inner);
        let current = match held.take() {
            Some(leaf) => leaf,
            None => self.lines()?.last().map(|line| line.id.clone()),
        };
        let written = self.write_after(current, entries);
        *held = Some(match &written {
            Ok(leaf) => leaf.clone(),
            // Nothing is known to be written: read the file again next time.
            Err(_) => return written,
        });
        written
    }

    fn write_after(
        &self,
        parent: Option<String>,
        entries: impl IntoIterator<Item = Entry>,
    ) -> Result<Option<String>> {
        let mut text = String::new();
        let mut leaf = parent;
        for entry in entries {
            let line = Line {
                id: uuid::Uuid::new_v4().simple().to_string(),
                parent_id: leaf.take(),
                timestamp: now_ms(),
                entry,
            };
            text.push_str(&serde_json::to_string(&line)?);
            text.push('\n');
            leaf = Some(line.id);
        }
        if text.is_empty() {
            return Ok(leaf);
        }
        let mut file = OpenOptions::new()
            .append(true)
            .open(&self.path)
            .with_context(|| format!("open {}", self.path.display()))?;
        file.write_all(text.as_bytes())?;
        file.sync_data()?;
        Ok(leaf)
    }
}

/// The headers of the sessions recorded in `dir`, newest first.
pub(crate) fn sessions(dir: &Path) -> Vec<Header> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut headers: BTreeMap<(u64, String), Header> = BTreeMap::new();
    for entry in read.flatten() {
        let path = entry.path();
        if path
            .extension()
            .is_none_or(|extension| extension != "jsonl")
        {
            continue;
        }
        let Some(id) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        if let Ok(header) = Record::at(dir, id).header() {
            headers.insert((header.timestamp, header.id.clone()), header);
        }
    }
    headers.into_values().rev().collect()
}

pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64)
}

#[cfg(test)]
mod tests;
