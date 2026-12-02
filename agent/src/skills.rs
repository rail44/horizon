//! Skills (docs/agent-oikit-runtime-design.md, "skill"): `SKILL.md`
//! directories of the Agent Skills format, listed in the system prompt by
//! name and description and loaded by the model with oi-kit's `load_skill`
//! when one fits. A project's are found from where the session works up to
//! its repository's top level, in `.horizon/skills`, `.agents/skills` and
//! `.claude/skills` at each level; then the user's, in `~/.agents/skills`
//! and `~/.claude/skills`. Of skills sharing a name, the first found is
//! kept: the nearest project's, and of one level `.horizon`'s.

use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow};
use async_trait::async_trait;
use goose_acp_types::custom_requests::SourceEntry;
use oi_kit_agent::skills::{SkillRoot, SkillSource, discover_skills};
use serde::Deserialize;

use crate::tools::HasPlace;

/// The name of the system prompt's section listing the skills.
pub(crate) const SECTION: &str = "skills";

/// The directories under a project's level, and the user's home, skills
/// are found in; the first wins.
const PROJECT_DIRS: &[&str] = &[".horizon/skills", ".agents/skills", ".claude/skills"];
const USER_DIRS: &[&str] = &[".agents/skills", ".claude/skills"];

/// The listing's size when the window is not known, in characters.
const UNKNOWN_WINDOW_BUDGET: usize = 8_000;
/// The share of the window the listing may take, in hundredths.
const WINDOW_PERCENT: usize = 2;
/// A description is not cut shorter than this, in characters; skills are
/// left out instead.
const SHORTEST_DESCRIPTION: usize = 40;
/// A skill's file `load_skill` reads, at most, in bytes.
const MAX_FILE_BYTES: u64 = 256 * 1024;

/// Where the user's skills are.
#[derive(Clone, Debug, Default)]
pub struct UserSkills(Vec<PathBuf>);

impl UserSkills {
    /// The user's skill directories under `home`.
    pub fn under(home: Option<&Path>) -> Self {
        Self(
            (home.into_iter())
                .flat_map(|home| USER_DIRS.iter().map(|dir| home.join(dir)))
                .collect(),
        )
    }

    /// The skills a session working in `root` has, in the order they are
    /// found; those a person alone may call left out.
    pub(crate) fn find(&self, root: &Path) -> Vec<SourceEntry> {
        let project = (levels(root).into_iter())
            .flat_map(|level| PROJECT_DIRS.iter().map(move |dir| level.join(dir)))
            .map(|path| (path, false));
        let user = (self.0.iter()).map(|path| (path.clone(), true));
        let roots =
            (project.chain(user))
                .filter(|(path, _)| path.is_dir())
                .map(|(path, global)| SkillRoot {
                    path,
                    global,
                    writable: false,
                    preserve_path: false,
                });
        (discover_skills(roots).into_iter())
            .filter(|skill| !person_only(Path::new(&skill.path)))
            .collect()
    }
}

/// `root` and the directories above it, up to its repository's top level;
/// `root` alone outside a repository.
fn levels(root: &Path) -> Vec<PathBuf> {
    let top = (root.ancestors()).find(|dir| dir.join(".git").exists());
    match top {
        Some(top) => (root.ancestors())
            .take_while(|dir| dir.starts_with(top))
            .map(Path::to_path_buf)
            .collect(),
        None => vec![root.to_path_buf()],
    }
}

#[derive(Deserialize, Default)]
struct Frontmatter {
    #[serde(default, rename = "disable-model-invocation")]
    disable_model_invocation: bool,
}

/// Whether the skill in `dir` says only a person may call it.
fn person_only(dir: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(dir.join("SKILL.md")) else {
        return false;
    };
    let mut parts = text.splitn(3, "---");
    let (Some(_), Some(yaml)) = (parts.next(), parts.next()) else {
        return false;
    };
    (serde_yaml::from_str::<Frontmatter>(yaml)).is_ok_and(|front| front.disable_model_invocation)
}

/// The system prompt's section listing `skills`, within the budget a
/// window of `window` tokens gives; `None` when there are none.
pub(crate) fn section(skills: &[SourceEntry], window: Option<usize>) -> Option<String> {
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
    let line = |skill: &SourceEntry, cap: usize| {
        let description: String = skill.description.trim().chars().take(cap).collect();
        let cut = if description.chars().count() < skill.description.trim().chars().count() {
            "…"
        } else {
            ""
        };
        format!("\n- {}: {description}{cut} ({})", skill.name, skill.path)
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

/// The skills of the place a session works in, for `load_skill`: found
/// again at each call, so a skill edited during the session is loaded as
/// it is now.
pub(crate) struct Found;

#[async_trait]
impl<S: HasPlace + Send + Sync> SkillSource<S> for Found {
    async fn skills(&self, session: &S) -> Result<Vec<SourceEntry>> {
        let place = session.place();
        Ok(place.user_skills().find(place.root()))
    }

    async fn read_supporting_file(&self, skill: &SourceEntry, relative: &Path) -> Result<String> {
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

#[cfg(test)]
mod tests;
