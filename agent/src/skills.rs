//! Skills (docs/agent-oikit-runtime-design.md, "skill"): `SKILL.md`
//! directories of the Agent Skills format, listed in the system prompt by
//! name and description and loaded by the model with oi-kit's `load_skill`
//! when one fits. A trusted project's are found from where the session
//! works up to its repository's top level, in `.horizon/skills` and
//! `.agents/skills` at each level; then the user's, in `~/.agents/skills`.
//! Of skills sharing a name, the first found is kept: the nearest
//! project's, and of one level `.horizon`'s.
//!
//! Under each place a skill is a directory holding `SKILL.md`, found down
//! to [`MAX_DEPTH`] levels and [`MAX_DIRS`] directories, past hidden
//! directories and `node_modules`, and not inside another skill. A
//! frontmatter that is not YAML for a value with `: ` in it, as many
//! skills written for other clients have, is read again with such values
//! quoted; one that still does not read is [`Unread`].

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow};
use async_trait::async_trait;
use oi_kit_agent::command::Command;
use oi_kit_agent::operation::{ConversationEffect, Emitter, Operation, OperationResult};
use oi_kit_agent::skills::{Skill, SkillKind, SkillOperation, SkillSource};
use oi_kit_provider_types::conversation::Conversation;
use rmcp::model::Tool;
use serde::Deserialize;
use serde_json::Value;
use std::sync::{Arc, Mutex, PoisonError};

use crate::context::{ObservedModel, Window};
use crate::prompting::Prompting;
use crate::text::cut;
use crate::tools::HasPlace;

/// The name of the system prompt's section listing the skills.
pub(crate) const SECTION: &str = "skills";

/// The directories under a project's level, and the user's home, skills
/// are found in; the first wins.
const PROJECT_DIRS: &[&str] = &[".horizon/skills", ".agents/skills"];
const USER_DIRS: &[&str] = &[".agents/skills"];

/// The listing's size when the window is not known, in characters.
const UNKNOWN_WINDOW_BUDGET: usize = 8_000;
/// The share of the window the listing may take, in hundredths.
const WINDOW_PERCENT: usize = 2;
/// A description is not cut shorter than this, in characters; skills are
/// left out instead.
const SHORTEST_DESCRIPTION: usize = 40;
/// A skill's file `load_skill` reads, at most, in bytes.
const MAX_FILE_BYTES: u64 = 256 * 1024;
/// How many levels below a place skills are looked for.
const MAX_DEPTH: usize = 6;
/// How many directories under a place are looked in, at most.
const MAX_DIRS: usize = 2_000;
/// Directories not looked in, besides hidden ones.
const SKIPPED: &[&str] = &["node_modules"];

/// What was found where a session works.
#[derive(Debug, Default)]
pub(crate) struct Scan {
    /// The skills, in the order they are found, the first of a name kept;
    /// those a person alone may call left out.
    pub(crate) skills: Vec<Skill>,
    /// The `SKILL.md` files that do not read as a skill.
    pub(crate) unread: Vec<Unread>,
}

/// A `SKILL.md` that does not read as a skill, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Unread {
    pub(crate) path: PathBuf,
    pub(crate) why: String,
}

/// The skills a session working in `root` has: its project's when
/// `prompting` trusts it, then the user's.
pub(crate) fn find(prompting: &Prompting, root: &Path) -> Vec<Skill> {
    scan(prompting, root).skills
}

/// [`find`], with the files that did not read.
pub(crate) fn scan(prompting: &Prompting, root: &Path) -> Scan {
    let project = (prompting.levels(root).into_iter())
        .flat_map(|level| PROJECT_DIRS.iter().map(move |dir| level.join(dir)))
        .map(|path| (path, false));
    let user = (prompting.home().into_iter())
        .flat_map(|home| USER_DIRS.iter().map(move |dir| home.join(dir)))
        .map(|path| (path, true));
    let mut scan = Scan::default();
    let mut names = HashSet::new();
    for (place, global) in project.chain(user) {
        for file in skill_files(&place) {
            match read(&file, global) {
                Ok(Some(skill)) => {
                    if names.insert(skill.name.clone()) {
                        scan.skills.push(skill);
                    }
                }
                Ok(None) => {}
                Err(why) => scan.unread.push(Unread { path: file, why }),
            }
        }
    }
    scan
}

/// The `SKILL.md` files under `place`, nearest first and by name within a
/// level, within the bounds.
fn skill_files(place: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut visited = HashSet::new();
    let mut waiting = VecDeque::from([(place.to_path_buf(), 0)]);
    while let Some((dir, depth)) = waiting.pop_front() {
        if visited.len() >= MAX_DIRS {
            break;
        }
        let Some(dir) = first_visit(dir, &mut visited) else {
            continue;
        };
        if let Some(file) = skill_in(&dir, depth) {
            files.push(file);
        } else if depth < MAX_DEPTH {
            waiting.extend(
                subdirectories(&dir)
                    .into_iter()
                    .map(|below| (below, depth + 1)),
            );
        }
    }
    files
}

/// `dir`, when this is the first time it is looked in: it resolves, and is
/// now marked as looked in; `None` when it does not resolve or was looked
/// in before.
fn first_visit(dir: PathBuf, visited: &mut HashSet<PathBuf>) -> Option<PathBuf> {
    let canonical = dir.canonicalize().ok()?;
    visited.insert(canonical).then_some(dir)
}

/// The `SKILL.md` of `dir`, `depth` levels below a place: `None` for the
/// place itself, which is no skill, and for a directory that holds none.
fn skill_in(dir: &Path, depth: usize) -> Option<PathBuf> {
    let file = dir.join("SKILL.md");
    (depth > 0 && file.is_file()).then_some(file)
}

/// The directories in `dir` looked in, by name: not hidden, not skipped.
fn subdirectories(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = (entries.flatten())
        .map(|entry| entry.path())
        .filter(|path| {
            let name = path.file_name().and_then(|name| name.to_str());
            name.is_some_and(|name| !name.starts_with('.') && !SKIPPED.contains(&name))
                && path.is_dir()
        })
        .collect();
    dirs.sort();
    dirs
}

#[derive(Deserialize)]
struct Frontmatter {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    description: String,
    #[serde(default)]
    metadata: HashMap<String, Value>,
    #[serde(default, rename = "disable-model-invocation")]
    disable_model_invocation: bool,
}

/// The skill `file` is, `global` when it is the user's; `None` for one a
/// person alone may call; why it is no skill when it does not read.
fn read(file: &Path, global: bool) -> Result<Option<Skill>, String> {
    let text = std::fs::read_to_string(file).map_err(|why| why.to_string())?;
    let (yaml, body) = split(&text).ok_or("it has no frontmatter between `---` lines")?;
    let front = frontmatter(yaml)?;
    let name = (front.name.filter(|name| !name.trim().is_empty()))
        .ok_or("its frontmatter has no `name`")?;
    if name.contains('/') {
        return Err(format!("its name `{name}` has a `/` in it"));
    }
    if front.disable_model_invocation {
        return Ok(None);
    }
    let dir = (file.parent())
        .and_then(|dir| dir.canonicalize().ok())
        .ok_or("its directory does not resolve")?;
    Ok(Some(Skill {
        kind: SkillKind::Filesystem,
        name,
        description: front.description,
        content: body.trim().to_string(),
        supporting_files: supporting_files(&dir),
        path: dir.to_string_lossy().into_owned(),
        global,
        writable: false,
        properties: front.metadata,
    }))
}

/// The frontmatter of `text` and its body: what is between a first line
/// `---` and the next line `---`, and what follows.
fn split(text: &str) -> Option<(&str, &str)> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let rest = text
        .strip_prefix("---\n")
        .or_else(|| text.strip_prefix("---\r\n"))?;
    let mut at = 0;
    for line in rest.split_inclusive('\n') {
        if line.trim_end() == "---" {
            return Some((&rest[..at], &rest[at + line.len()..]));
        }
        at += line.len();
    }
    None
}

/// `yaml` read as a skill's frontmatter; read again with [`quoted`]
/// values when it is not YAML as written.
fn frontmatter(yaml: &str) -> Result<Frontmatter, String> {
    let first = match serde_yaml::from_str(yaml) {
        Ok(front) => return Ok(front),
        Err(why) => why,
    };
    (quoted(yaml).and_then(|again| serde_yaml::from_str(&again).ok()))
        .ok_or_else(|| format!("its frontmatter is not YAML: {first}"))
}

/// `yaml` with each top-level value that has `: ` in it, unquoted, in
/// single quotes; `None` when there is none.
fn quoted(yaml: &str) -> Option<String> {
    let mut changed = false;
    let lines: Vec<String> = (yaml.lines())
        .map(|line| {
            let Some((key, value)) = line.split_once(": ") else {
                return line.to_string();
            };
            let plain_key = !key.is_empty()
                && (key.chars()).all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
            let value = value.trim();
            let bare = !value.starts_with(['\'', '"', '|', '>', '[', '{']);
            if !(plain_key && bare && value.contains(": ")) {
                return line.to_string();
            }
            changed = true;
            format!("{key}: '{}'", value.replace('\'', "''"))
        })
        .collect();
    changed.then(|| lines.join("\n"))
}

/// The files of the skill in `dir` besides its `SKILL.md`, not inside a
/// skill below it, within the bounds.
fn supporting_files(dir: &Path) -> Vec<String> {
    let mut files = Vec::new();
    let mut visited = BTreeSet::new();
    let mut waiting = VecDeque::from([dir.to_path_buf()]);
    while let Some(at) = waiting.pop_front() {
        if visited.len() >= MAX_DIRS || !visited.insert(at.clone()) {
            continue;
        }
        let (here, below) = entries(&at, dir);
        files.extend(here);
        waiting.extend(below);
    }
    files
}

/// The files of the skill in `root` among the entries of the directory
/// `at`, by name, and the directories among them to look in next; both
/// empty when `at` does not read.
fn entries(at: &Path, root: &Path) -> (Vec<String>, Vec<PathBuf>) {
    let Ok(read) = std::fs::read_dir(at) else {
        return (Vec::new(), Vec::new());
    };
    let mut paths: Vec<PathBuf> = read.flatten().map(|entry| entry.path()).collect();
    paths.sort();
    let mut files = Vec::new();
    let mut below = Vec::new();
    for path in paths {
        match entry(&path, at, root) {
            Entry::File => files.push(path.to_string_lossy().into_owned()),
            Entry::Below => below.push(path),
            Entry::Skipped => {}
        }
    }
    (files, below)
}

/// What one entry of a skill's directory is to [`supporting_files`].
enum Entry {
    /// A file of the skill.
    File,
    /// A directory that is no skill itself, looked in next.
    Below,
    /// Hidden, a skill of its own, or the skill's own `SKILL.md`.
    Skipped,
}

/// What the path `path` in `at`, a directory of the skill in `root`, is.
fn entry(path: &Path, at: &Path, root: &Path) -> Entry {
    let name = path.file_name().and_then(|name| name.to_str());
    if name.is_none_or(|name| name.starts_with('.')) {
        return Entry::Skipped;
    }
    if path.is_dir() {
        return if path.join("SKILL.md").is_file() {
            Entry::Skipped
        } else {
            Entry::Below
        };
    }
    if at == root && name == Some("SKILL.md") {
        return Entry::Skipped;
    }
    Entry::File
}

/// The system prompt's section listing `skills`, within the budget a
/// window of `window` tokens gives; `None` when there are none. A
/// project's skill is listed by its directory from `root`, where the
/// session works, so a repository and a worktree of it list theirs the
/// same; the user's by its whole path.
pub(crate) fn section(skills: &[Skill], root: &Path, window: Option<usize>) -> Option<String> {
    if skills.is_empty() {
        return None;
    }
    let budget = (window
        .map(|tokens| tokens * crate::context::CHARS_PER_TOKEN * WINDOW_PERCENT / 100))
    .unwrap_or(UNKNOWN_WINDOW_BUDGET);
    let header = "# Skills\n\nThese skills hold instructions for particular kinds of work. When \
                  one fits the task, or the user names it, load it with `load_skill` before \
                  acting, and follow it. Read a file a skill refers to with \
                  `load_skill(\"<skill>/<path>\")`; run its scripts from the directory given.";
    let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let line = |skill: &Skill, cap: usize| {
        let (description, cut) = cut(skill.description.trim(), cap);
        let more = if cut { "…" } else { "" };
        let dir = directory(skill, &root);
        format!("\n- {}: {description}{more} ({dir})", skill.name)
    };
    let size = |lines: &[String]| header.len() + lines.iter().map(String::len).sum::<usize>();
    let longest = (skills.iter())
        .map(|skill| skill.description.chars().count())
        .max()
        .unwrap_or(0);
    let mut cap = longest;
    let mut lines: Vec<String> = skills.iter().map(|skill| line(skill, cap)).collect();
    while size(&lines) > budget && cap > SHORTEST_DESCRIPTION {
        cap = (cap * 3 / 4).max(SHORTEST_DESCRIPTION);
        lines = skills.iter().map(|skill| line(skill, cap)).collect();
    }
    let mut left_out = 0;
    while size(&lines) > budget && lines.len() > 1 {
        lines.pop();
        left_out += 1;
    }
    let mut text = format!("{header}\n{}", lines.concat());
    if left_out > 0 {
        text.push_str(&format!("\n\n({left_out} more skills are not listed.)"));
    }
    Some(text)
}

/// The directory of `skill` as the listing gives it: a project's from
/// `root` (`..` for each level above it), the user's and any that is
/// not at or above `root` by its whole path.
fn directory(skill: &Skill, root: &Path) -> String {
    let path = Path::new(&skill.path);
    if skill.global {
        return skill.path.clone();
    }
    (root.ancestors().enumerate())
        .find_map(|(above, level)| {
            let below = path.strip_prefix(level).ok()?;
            let from_root: PathBuf = (std::iter::repeat_n(Path::new(".."), above))
                .chain([below])
                .collect();
            Some(from_root.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| skill.path.clone())
}

/// The skills of the place a session works in, for `load_skill`: found
/// again at each call, so a skill edited during the session is loaded as
/// it is now.
pub(crate) struct Found {
    prompting: Arc<Prompting>,
}

#[async_trait]
impl<S: HasPlace + Send + Sync> SkillSource<S> for Found {
    async fn skills(&self, session: &S) -> Result<Vec<Skill>> {
        Ok(find(&self.prompting, session.place().root()))
    }

    async fn read_supporting_file(&self, skill: &Skill, relative: &Path) -> Result<String> {
        let path = Path::new(&skill.path).join(relative);
        let size = std::fs::metadata(&path)?.len();
        if size > MAX_FILE_BYTES {
            return Err(anyhow!(
                "the file is {size} bytes, over the {MAX_FILE_BYTES} byte limit"
            ));
        }
        std::fs::read_to_string(&path).map_err(|why| anyhow!("{why}"))
    }
}

/// Its step for `turn`: when skills were found where the session works.
/// A skill file that did not read is shown to the session's client, once
/// a session.
pub(crate) fn step<'a>(turn: &crate::assembly::Turn<'a>) -> Option<crate::assembly::TurnStep<'a>> {
    let prompting = &turn.run.services.prompting;
    let place = turn.store.place();
    let scan = scan(prompting, place.root());
    let told = turn.store.data.get_or_default::<Told>();
    for unread in told.first(scan.unread) {
        eprintln!(
            "rad-agent: skill {} left out: {}",
            unread.path.display(),
            unread.why
        );
        (turn.run.show)(crate::parts::Shown::Notice {
            severity: crate::parts::Severity::Warning,
            title: "A skill is not available".to_string(),
            description: format!("{}: {}", unread.path.display(), unread.why),
        });
    }
    let skills = Skills::new(
        &scan.skills,
        place.root(),
        prompting.clone(),
        turn.run.model.window.clone(),
    )?;
    Some(oi_kit_agent::machine::Step::Operation(Arc::new(skills)))
}

#[cfg(test)]
mod tests;

/// The skills a session has, as a step: oi-kit's `load_skill` over the
/// skills found where the session works, and the listing [`section`] makes
/// of them as the step's section of the system prompt.
pub(crate) struct Skills<S: 'static> {
    loading: SkillOperation<'static, S>,
    skills: Vec<Skill>,
    root: PathBuf,
    window: Arc<Window>,
    /// The window the section was rendered for, and the section.
    rendered: Mutex<Option<(Option<usize>, Option<String>)>>,
}

impl<S: HasPlace + Send + Sync + 'static> Skills<S> {
    /// The step for `skills`, listed from `root` within the session's window,
    /// loaded again as `prompting` finds them; `None` when there are none.
    pub(crate) fn new(
        skills: &[Skill],
        root: &Path,
        prompting: Arc<Prompting>,
        window: Arc<Window>,
    ) -> Option<Self> {
        (!skills.is_empty()).then(|| Self {
            loading: SkillOperation::new(Arc::new(Found { prompting })),
            skills: skills.to_vec(),
            root: root.to_path_buf(),
            window,
            rendered: Mutex::new(None),
        })
    }
}

#[async_trait]
impl<S, E> Operation<S, E> for Skills<S>
where
    S: HasPlace + ObservedModel + Send + Sync + 'static,
    E: From<ConversationEffect> + Send + 'static,
{
    fn name(&self) -> &'static str {
        Operation::<S, E>::name(&self.loading)
    }

    async fn commands(&self, session: &S) -> Result<Vec<Command<'_, S, E>>> {
        Operation::<S, E>::commands(&self.loading, session).await
    }

    async fn inference_tools(&self, session: &S) -> Result<Vec<Tool>> {
        Operation::<S, E>::inference_tools(&self.loading, session).await
    }

    async fn prompt_parts(
        &self,
        session: &S,
        _conversation: &Conversation,
    ) -> Result<Vec<(String, String)>> {
        let window = self
            .window
            .tokens_for_session(session.observed_model())
            .await;
        let rendered = {
            let mut cached = self.rendered.lock().unwrap_or_else(PoisonError::into_inner);
            match cached.as_ref() {
                Some((at, text)) if *at == window => text.clone(),
                _ => {
                    let text = section(&self.skills, &self.root, window);
                    *cached = Some((window, text.clone()));
                    text
                }
            }
        };
        Ok((rendered.into_iter())
            .map(|text| (SECTION.to_string(), text))
            .collect())
    }

    async fn finalize_cancellation(
        &self,
        session: &S,
        conversation: &Conversation,
        emit: &Emitter,
    ) -> Vec<E> {
        Operation::<S, E>::finalize_cancellation(&self.loading, session, conversation, emit).await
    }

    async fn run(
        &self,
        session: &S,
        conversation: &Conversation,
        emit: &Emitter,
    ) -> Result<OperationResult<E>> {
        Operation::<S, E>::run(&self.loading, session, conversation, emit).await
    }
}

/// The skill files that did not read the session's client was told of.
#[derive(Default)]
pub(crate) struct Told(std::sync::Mutex<std::collections::BTreeSet<PathBuf>>);

impl Told {
    /// Of `unread`, those the client was not told of yet, now told.
    pub(crate) fn first(&self, unread: Vec<Unread>) -> Vec<Unread> {
        let mut told = (self.0.lock()).unwrap_or_else(std::sync::PoisonError::into_inner);
        (unread.into_iter())
            .filter(|unread| told.insert(unread.path.clone()))
            .collect()
    }
}

/// How a call of `load_skill` is shown.
pub(crate) struct Loading;

impl crate::parts::ShowsCalls for Loading {
    fn call(&self, name: &str, input: &serde_json::Value) -> Option<crate::parts::Call> {
        let skill = input.get("name").and_then(serde_json::Value::as_str);
        (name == "load_skill").then(|| {
            crate::parts::Call::of(
                format!("Load skill {}", skill.unwrap_or_default()),
                crate::parts::Kind::Read,
            )
        })
    }
}
