//! Git worktrees (docs/agent-oikit-runtime-design.md, "worktree と主チェック
//! アウト"): what kind of checkout a session works in, `worktree_enter`, which
//! moves a session into a worktree of its own, and what is removed of one
//! when its session is terminated.
//!
//! A worktree is made at `<toplevel>/.horizon/worktrees/<name>`, on a new
//! branch `horizon/<name>` at the session's `HEAD`. The files the
//! repository ignores are not in it, except those `.worktreeinclude` (in
//! `.gitignore`'s syntax, at the top level) names, which are copied.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use ignore::gitignore::GitignoreBuilder;
use oi_kit_provider_types::conversation::Conversation;
use oi_kit_provider_types::conversation::message::MessageContent;
use serde::{Deserialize, Serialize};

use async_trait::async_trait;
use rmcp::model::Tool;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::bash::GIT_ROUTING;
use super::input::{self, NoArguments};
use super::output::{self as response, Response};
use super::{Group, Reach, Working, decoded, not_a_tool, schema};
use crate::parts::{Part, Severity, Shown, ShowsCalls};
use crate::record::{Record, fold};

/// The name of the tool.
pub(crate) const TOOL: &str = "worktree_enter";
/// Where worktrees are made, under the repository's top level.
const WORKTREES: &str = ".horizon/worktrees";
/// The prefix of a worktree's branch.
const BRANCH_PREFIX: &str = "horizon/";

/// What kind of checkout a directory is in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Checkout {
    /// The repository's own working tree, whose `.git` is its directory.
    Primary,
    /// A linked worktree, whose `.git` is a file naming its directory.
    Linked,
    /// No repository's.
    None,
}

/// The checkout `dir` is in: the first `.git` found from it upwards.
pub(crate) fn checkout(dir: &Path) -> Checkout {
    for ancestor in dir.ancestors() {
        let dot_git = ancestor.join(".git");
        if dot_git.is_dir() {
            return Checkout::Primary;
        }
        if dot_git.is_file() {
            return Checkout::Linked;
        }
    }
    Checkout::None
}

/// Where git keeps a checkout's metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum GitDirs {
    /// A primary checkout's `.git` directory.
    Primary { dot_git: PathBuf },
    /// A linked worktree's `.git` file, and the repository's common
    /// directory, which holds the worktree's own as `worktrees/<id>`.
    Linked { dot_git: PathBuf, common: PathBuf },
}

/// The git directories of the checkout `dir` is in; `None` outside a
/// repository, or for a `.git` file that does not read.
pub(crate) fn git_dirs(dir: &Path) -> Option<GitDirs> {
    let dot_git = (dir.ancestors())
        .map(|ancestor| ancestor.join(".git"))
        .find(|dot_git| dot_git.exists())?;
    if dot_git.is_dir() {
        return Some(GitDirs::Primary { dot_git });
    }
    let text = std::fs::read_to_string(&dot_git).ok()?;
    let gitdir = PathBuf::from(text.trim().strip_prefix("gitdir:")?.trim());
    let gitdir = match gitdir.is_absolute() {
        true => gitdir,
        false => dot_git.parent()?.join(gitdir),
    };
    let common = match std::fs::read_to_string(gitdir.join("commondir")) {
        Ok(relative) => gitdir.join(relative.trim()),
        Err(_) => gitdir,
    };
    Some(GitDirs::Linked {
        dot_git,
        common: common.canonicalize().ok()?,
    })
}

/// The directory a session's project is known by: the top level of the
/// repository's main checkout that `dir` is in, or `dir` itself outside a
/// repository, canonicalized.
pub(crate) fn project_root(dir: &Path) -> Option<PathBuf> {
    let top = match git_dirs(dir) {
        Some(GitDirs::Primary { dot_git }) => dot_git.parent().map(Path::to_path_buf),
        Some(GitDirs::Linked { common, .. }) => common.parent().map(Path::to_path_buf),
        None => Some(dir.to_path_buf()),
    }?;
    Some(top.canonicalize().unwrap_or(top))
}

/// The repository a directory is in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Repository {
    /// The top level of its primary checkout; `None` for a worktree of a
    /// repository that has none.
    pub(crate) primary: Option<PathBuf>,
    /// The branch checked out in the directory; `None` on a detached
    /// `HEAD`.
    pub(crate) branch: Option<String>,
    /// Its remotes and their URLs, without the user a URL names.
    pub(crate) remotes: BTreeMap<String, String>,
}

impl Repository {
    /// The repository `dir` is in, as its git directories and git say it;
    /// `None` outside one.
    pub(crate) fn of(dir: &Path) -> Option<Self> {
        let common = match git_dirs(dir)? {
            GitDirs::Primary { dot_git } => dot_git,
            GitDirs::Linked { common, .. } => common,
        };
        let primary = (common.file_name().is_some_and(|name| name == ".git"))
            .then(|| common.parent().map(Path::to_path_buf))
            .flatten();
        let branch = (git(dir, &["symbolic-ref", "--short", "-q", "HEAD"]).ok())
            .filter(|branch| !branch.is_empty());
        // Git fails when the repository has no remote.
        let urls = git(dir, &["config", "--get-regexp", r"^remote\..*\.url$"]).unwrap_or_default();
        let remotes = (urls.lines())
            .filter_map(|line| {
                let (key, url) = line.split_once(' ')?;
                let name = key.strip_prefix("remote.")?.strip_suffix(".url")?;
                Some((name.to_string(), without_user(url)))
            })
            .collect();
        Some(Self {
            primary,
            branch,
            remotes,
        })
    }
}

/// `url` without the user, and the password, before its host: a token kept
/// in a remote's URL is not said further.
fn without_user(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_string();
    };
    let (authority, path) = match rest.split_once('/') {
        Some((authority, path)) => (authority, Some(path)),
        None => (rest, None),
    };
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    match path {
        Some(path) => format!("{scheme}://{host}/{path}"),
        None => format!("{scheme}://{host}"),
    }
}

/// A worktree a session entered, as its call's result says it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Entered {
    /// Where the session works now: the worktree, or the same directory
    /// within it when the session worked below its top level.
    pub(crate) root: PathBuf,
    /// The worktree's top level.
    pub(crate) worktree: PathBuf,
    pub(crate) branch: String,
    /// The commit it was made at.
    pub(crate) base: String,
    /// The ignored files `.worktreeinclude` named, copied into it.
    pub(crate) copied: Vec<String>,
}

/// The worktree the session of `conversation` entered last, as the result
/// of its call says it; `None` when it entered none.
pub(crate) fn entered(conversation: &Conversation) -> Option<Entered> {
    let contents = || conversation.iter().flat_map(|message| &message.content);
    let calls: Vec<&str> = contents()
        .filter_map(MessageContent::as_tool_request)
        .filter(|request| (request.tool_call.as_ref()).is_ok_and(|call| call.name.as_ref() == TOOL))
        .map(|request| request.id.as_str())
        .collect();
    contents()
        .filter_map(MessageContent::as_tool_response)
        .filter(|response| calls.contains(&response.id.as_str()))
        .filter_map(|response| {
            let result = response.tool_result.as_ref().ok()?;
            if result.is_error == Some(true) {
                return None;
            }
            serde_json::from_value(result.structured_content.clone()?).ok()
        })
        .next_back()
}

/// Makes a worktree for a session working in `root`, and copies into it
/// what `.worktreeinclude` names; or why not.
pub(crate) fn enter(root: &Path) -> Result<Entered, String> {
    match checkout(root) {
        Checkout::Primary => {}
        Checkout::Linked => {
            return Err(format!(
                "`{}` is already a worktree of its own; the session stays here",
                root.display()
            ));
        }
        Checkout::None => {
            return Err(format!("`{}` is in no Git repository", root.display()));
        }
    }
    let toplevel = PathBuf::from(git(root, &["rev-parse", "--show-toplevel"])?);
    let base = git(root, &["rev-parse", "HEAD"])?;
    let name = uuid::Uuid::new_v4().simple().to_string()[..8].to_string();
    let worktree = toplevel.join(WORKTREES).join(&name);
    let branch = format!("{BRANCH_PREFIX}{name}");
    exclude(&toplevel)?;
    let path = worktree.to_string_lossy();
    git(&toplevel, &["worktree", "add", "-b", &branch, &path, &base])?;
    let copied = copy_included(&toplevel, &worktree);
    // A session below the top level goes on in the same directory of the
    // worktree, when it has one.
    let within = (root.strip_prefix(&toplevel).ok())
        .filter(|within| !within.as_os_str().is_empty())
        .map(|within| worktree.join(within))
        .filter(|below| below.is_dir());
    Ok(Entered {
        root: within.unwrap_or_else(|| worktree.clone()),
        worktree,
        branch,
        base,
        copied,
    })
}

/// What removing a terminated session's worktree left of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Cleanup {
    /// Nothing was removed: the worktree was gone already.
    Nothing,
    /// The worktree and its branch: the worktree had no change, and the
    /// branch no commit beyond the one it was made at.
    WorktreeAndBranch,
    /// The worktree alone: its branch stays, holding the commits it has.
    WorktreeOnly,
}

/// Removes `entered`'s worktree when it has no changes, and its branch when
/// the branch has no commit beyond the one the worktree was made at. What
/// was removed; why the worktree was kept, when it was.
pub(crate) fn remove_if_clean(entered: &Entered) -> Result<Cleanup, String> {
    let worktree = &entered.worktree;
    if !worktree.is_dir() {
        return Ok(Cleanup::Nothing);
    }
    let changes = git(worktree, &["status", "--porcelain"])?;
    if !changes.is_empty() {
        return Err(format!(
            "the worktree `{}` has changes, and is kept",
            worktree.display()
        ));
    }
    let toplevel = (worktree.ancestors())
        .find(|ancestor| ancestor.join(".git").is_dir())
        .ok_or_else(|| "the repository of the worktree is gone".to_string())?;
    let head = git(worktree, &["rev-parse", "HEAD"])?;
    let path = worktree.to_string_lossy();
    git(toplevel, &["worktree", "remove", &path])?;
    if head != entered.base {
        return Ok(Cleanup::WorktreeOnly);
    }
    git(toplevel, &["branch", "-D", &entered.branch])?;
    Ok(Cleanup::WorktreeAndBranch)
}

/// Keeps the worktrees out of the repository's status, unless something
/// already does.
fn exclude(toplevel: &Path) -> Result<(), String> {
    let probe = format!("{WORKTREES}/probe");
    let ignored = git_status(toplevel, &["check-ignore", "-q", &probe])?;
    if ignored {
        return Ok(());
    }
    let excludes = PathBuf::from(git(toplevel, &["rev-parse", "--git-path", "info/exclude"])?);
    let excludes = if excludes.is_absolute() {
        excludes
    } else {
        toplevel.join(excludes)
    };
    if let Some(dir) = excludes.parent() {
        std::fs::create_dir_all(dir).map_err(|error| error.to_string())?;
    }
    let mut text = std::fs::read_to_string(&excludes).unwrap_or_default();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(&format!("/{WORKTREES}/\n"));
    std::fs::write(&excludes, text).map_err(|error| error.to_string())
}

/// Copies the ignored files and directories of `toplevel` that its
/// `.worktreeinclude` names into `worktree`; their paths. A directory the
/// repository ignores whole is copied when it is named itself, and not
/// looked into otherwise.
fn copy_included(toplevel: &Path, worktree: &Path) -> Vec<String> {
    let include = toplevel.join(".worktreeinclude");
    if !include.is_file() {
        return Vec::new();
    }
    let mut builder = GitignoreBuilder::new(toplevel);
    if builder.add(&include).is_some() {
        return Vec::new();
    }
    let Ok(patterns) = builder.build() else {
        return Vec::new();
    };
    let Ok(listed) = git(
        toplevel,
        &[
            "ls-files",
            "--others",
            "--ignored",
            "--exclude-standard",
            "--directory",
        ],
    ) else {
        return Vec::new();
    };
    let mut copied = Vec::new();
    for entry in listed.lines().filter(|line| !line.is_empty()) {
        let relative = entry.trim_end_matches('/');
        if relative.starts_with(WORKTREES) {
            continue;
        }
        let source = toplevel.join(relative);
        let is_dir = source.is_dir();
        if !patterns.matched(relative, is_dir).is_ignore() {
            continue;
        }
        if copy(&source, &worktree.join(relative)).is_ok() {
            copied.push(relative.to_string());
        }
    }
    copied
}

fn copy(source: &Path, target: &Path) -> std::io::Result<()> {
    if source.is_dir() {
        std::fs::create_dir_all(target)?;
        for entry in std::fs::read_dir(source)? {
            let entry = entry?;
            copy(&entry.path(), &target.join(entry.file_name()))?;
        }
        return Ok(());
    }
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::copy(source, target).map(|_| ())
}

/// Git in `dir`, routed to `dir`'s repository whatever the process's
/// environment says.
fn command(dir: &Path, args: &[&str]) -> Command {
    let mut command = oi_kit_agent::subprocess::git_command();
    command.current_dir(dir).args(args);
    for key in GIT_ROUTING {
        command.env_remove(key);
    }
    // A test build's git reads no configuration but the repository's own:
    // the machine's global and system files are not a test's to read, and
    // a global `core.hooksPath` would run its hooks from every fixture
    // commit. The binary reads the owner's configuration, whose repository
    // it works in.
    #[cfg(test)]
    for (key, value) in [
        ("GIT_CONFIG_NOSYSTEM", "1"),
        ("GIT_CONFIG_GLOBAL", "/dev/null"),
    ] {
        command.env(key, value);
    }
    command
}

/// What git prints, trimmed; or what it says went wrong.
fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let output = (command(dir, args).output())
        .map_err(|error| format!("git {}: {error}", args.join(" ")))?;
    if !output.status.success() {
        return Err(format!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Whether git succeeds; an error when it cannot be run.
fn git_status(dir: &Path, args: &[&str]) -> Result<bool, String> {
    (command(dir, args).output())
        .map(|output| output.status.success())
        .map_err(|error| format!("git {}: {error}", args.join(" ")))
}

/// The worktree a session entered, as a part of it: the client reads where
/// the session works when it resumes there, and the worktree goes with the
/// session unless it has changes, its branch staying when it has commits of
/// its own.
pub(crate) struct WorktreePart {
    record: Record,
}

impl WorktreePart {
    pub(crate) fn new(record: Record) -> Self {
        Self { record }
    }

    fn entered(&self) -> Option<Entered> {
        entered(&fold(&self.record.lines().ok()?).conversation)
    }
}

impl Part for WorktreePart {
    fn resumed(&self) -> Vec<Shown> {
        (self.entered().map(|_| Shown::Moved).into_iter()).collect()
    }

    fn closed(&self) -> Vec<Shown> {
        let Some(entered) = self.entered() else {
            return Vec::new();
        };
        match remove_if_clean(&entered) {
            Ok(Cleanup::Nothing | Cleanup::WorktreeAndBranch) => Vec::new(),
            Ok(Cleanup::WorktreeOnly) => vec![Shown::Notice {
                severity: Severity::Info,
                title: "The session's worktree is removed".to_string(),
                description: format!(
                    "the branch `{}` holds the session's commits",
                    entered.branch
                ),
            }],
            Err(why) => vec![Shown::Notice {
                severity: Severity::Info,
                title: "The session's worktree is kept".to_string(),
                description: why,
            }],
        }
    }
}

/// `worktree_enter` as a group.
pub(crate) struct Worktree;

impl Worktree {
    /// Whether `arguments` are the input of `name`, `worktree_enter`: it
    /// takes none.
    fn parse(name: &str, arguments: Value) -> Result<(), Response> {
        match name {
            TOOL => decoded::<NoArguments>(name, arguments).map(|_| ()),
            other => Err(not_a_tool(other)),
        }
    }
}

#[async_trait]
impl Group for Worktree {
    fn definitions(&self) -> Vec<Tool> {
        let tool =
            |name: &'static str, description: String, schema| Tool::new(name, description, schema);
        vec![tool(
            TOOL,
            "Move this session into a new git worktree of its repository, on a new branch \
             `horizon/<name>` at the current HEAD, made under `.horizon/worktrees/` at the \
             repository's top level. Use it when the person or the project's instructions \
             (AGENTS.md) ask you to work in a worktree, or before writing a \
             repository's primary checkout, which the sandbox does not write until a person \
             allows it. From the next call on, every tool works there and relative paths \
             resolve there. Uncommitted changes are not carried over; files the repository \
             ignores are copied only when `.worktreeinclude` names them. The worktree is \
             removed when the session is terminated, unless it holds changes; its branch is \
             kept when it has commits of its own. Takes no arguments."
                .to_string(),
            schema::<input::NoArguments>(),
        )]
    }

    fn offered_writing_nowhere(&self, _name: &str) -> bool {
        false
    }

    async fn run(
        &self,
        working: &Working,
        name: &str,
        arguments: Value,
        _cancel: &CancellationToken,
    ) -> Response {
        if let Err(response) = Self::parse(name, arguments) {
            return response;
        }
        let root = working.root().to_path_buf();
        let entered = tokio::task::spawn_blocking(move || enter(&root)).await;
        match entered {
            Ok(Ok(entered)) => Response::succeeded(entered),
            Ok(Err(message)) => response::error(message),
            Err(cause) => response::error(format!("the tool failed: {cause}")),
        }
    }

    /// It makes a worktree beside the checkout, and changes nothing in it.
    fn reach(&self, _working: &Working, name: &str, arguments: &Value) -> Option<Reach> {
        Self::parse(name, arguments.clone()).ok()?;
        Some(Reach {
            changes: Some("changes the repository"),
            ..Reach::default()
        })
    }
}

impl ShowsCalls for Worktree {
    fn call(&self, _name: &str, _input: &Value) -> Option<crate::parts::Call> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs git in `dir`, with a fixed author, and says what it printed.
    fn run(dir: &Path, args: &[&str]) -> String {
        let mut all = vec![
            "-c",
            "user.name=test",
            "-c",
            "user.email=test@example.com",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
        ];
        all.extend_from_slice(args);
        git(dir, &all).unwrap()
    }

    /// A repository in `dir` with one commit, ignoring `.env` and
    /// `target/`, its `.worktreeinclude` naming `.env`.
    fn repository(dir: &Path) -> PathBuf {
        let repo = dir.join("repo");
        std::fs::create_dir_all(repo.join("src")).unwrap();
        run(&repo, &["init", "-q"]);
        std::fs::write(repo.join(".gitignore"), ".env\ntarget/\n").unwrap();
        std::fs::write(repo.join(".worktreeinclude"), ".env\n").unwrap();
        std::fs::write(repo.join("src/lib.rs"), "fn main() {}\n").unwrap();
        run(&repo, &["add", "."]);
        run(&repo, &["commit", "-q", "-m", "first"]);
        std::fs::write(repo.join(".env"), "KEY=1\n").unwrap();
        std::fs::create_dir_all(repo.join("target")).unwrap();
        std::fs::write(repo.join("target/out"), "built").unwrap();
        repo.canonicalize().unwrap()
    }

    #[test]
    fn a_worktree_is_made_at_head_on_its_own_branch_with_what_worktreeinclude_names() {
        let dir = tempfile::tempdir().unwrap();
        let repo = repository(dir.path());
        let head = run(&repo, &["rev-parse", "HEAD"]);
        assert_eq!(checkout(&repo), Checkout::Primary);

        let entered = enter(&repo).unwrap();
        assert_eq!(entered.root, entered.worktree);
        assert!(
            entered
                .worktree
                .starts_with(repo.join(".horizon/worktrees"))
        );
        assert!(entered.branch.starts_with("horizon/"));
        assert_eq!(entered.base, head);
        assert_eq!(run(&entered.worktree, &["rev-parse", "HEAD"]), head);
        assert_eq!(checkout(&entered.worktree), Checkout::Linked);
        // `.env` is named, and copied; `target/` is not.
        assert_eq!(entered.copied, [".env"]);
        assert!(entered.worktree.join(".env").is_file());
        assert!(!entered.worktree.join("target").exists());
        // The primary checkout does not see the worktree.
        assert_eq!(run(&repo, &["status", "--porcelain"]), "");
        // From a directory below the top level, the session works in the
        // same directory of the worktree.
        let from_below = enter(&repo.join("src")).unwrap();
        assert_eq!(from_below.root, from_below.worktree.join("src"));
    }

    #[test]
    fn a_worktree_is_not_entered_from_a_worktree_or_outside_a_repository() {
        let dir = tempfile::tempdir().unwrap();
        let repo = repository(dir.path());
        let entered = enter(&repo).unwrap();
        assert!(
            enter(&entered.worktree)
                .unwrap_err()
                .contains("already a worktree")
        );
        let elsewhere = dir.path().join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        assert_eq!(checkout(&elsewhere), Checkout::None);
        assert!(enter(&elsewhere).unwrap_err().contains("no Git repository"));
    }

    #[test]
    fn a_checkout_and_a_worktree_of_it_name_the_same_repository() {
        let dir = tempfile::tempdir().unwrap();
        let repo = repository(dir.path());
        run(
            &repo,
            &[
                "remote",
                "add",
                "origin",
                "https://someone@example.com/owner/repo.git",
            ],
        );
        let primary = Repository::of(&repo.join("src")).unwrap();
        assert_eq!(primary.primary.as_deref(), Some(repo.as_path()));
        assert_eq!(primary.branch.as_deref(), Some("main"));
        assert_eq!(
            primary.remotes["origin"],
            "https://example.com/owner/repo.git"
        );

        let entered = enter(&repo).unwrap();
        let linked = Repository::of(&entered.root).unwrap();
        assert_eq!(linked.primary, primary.primary);
        assert_eq!(linked.branch.as_deref(), Some(entered.branch.as_str()));
        assert_eq!(linked.remotes, primary.remotes);

        assert_eq!(Repository::of(dir.path()), None);
        assert_eq!(
            without_user("git@example.com:owner/repo.git"),
            "git@example.com:owner/repo.git"
        );
    }

    #[test]
    fn a_linked_worktree_keeps_its_metadata_in_the_repositorys_common_directory() {
        let dir = tempfile::tempdir().unwrap();
        let repo = repository(dir.path());
        let entered = enter(&repo).unwrap();
        assert_eq!(
            git_dirs(&entered.worktree),
            Some(GitDirs::Linked {
                dot_git: entered.worktree.join(".git"),
                common: repo.join(".git"),
            })
        );
        assert_eq!(
            git_dirs(&repo.join("src")),
            Some(GitDirs::Primary {
                dot_git: repo.join(".git")
            })
        );
    }

    #[test]
    fn a_worktree_with_no_work_is_removed_and_one_with_work_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let repo = repository(dir.path());

        let unused = enter(&repo).unwrap();
        // What `.worktreeinclude` copied is ignored: it is no work.
        assert_eq!(
            remove_if_clean(&unused).unwrap(),
            Cleanup::WorktreeAndBranch
        );
        assert!(!unused.worktree.exists());
        let branches = run(&repo, &["branch", "--list", &unused.branch]);
        assert!(branches.is_empty(), "{branches}");

        let changed = enter(&repo).unwrap();
        std::fs::write(changed.worktree.join("new.txt"), "x").unwrap();
        assert!(
            remove_if_clean(&changed)
                .unwrap_err()
                .contains("has changes")
        );
        assert!(changed.worktree.is_dir());
    }

    #[test]
    fn a_clean_worktree_with_commits_is_removed_and_its_branch_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let repo = repository(dir.path());

        let committed = enter(&repo).unwrap();
        std::fs::write(committed.worktree.join("new.txt"), "x").unwrap();
        run(&committed.worktree, &["add", "new.txt"]);
        run(&committed.worktree, &["commit", "-q", "-m", "work"]);
        let commit = run(&committed.worktree, &["rev-parse", "HEAD"]);
        assert_ne!(commit, committed.base);

        assert_eq!(remove_if_clean(&committed).unwrap(), Cleanup::WorktreeOnly);
        assert!(!committed.worktree.exists());
        // The branch stays, with the commit the worktree made.
        assert_eq!(run(&repo, &["rev-parse", &committed.branch]), commit);
        assert_eq!(
            run(&repo, &["log", "-1", "--format=%s", &committed.branch]),
            "work"
        );
    }
}
