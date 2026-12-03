//! The `project-wiki` skill: the procedure for refreshing the wiki, written
//! so it does not depend on which agent runs it. Embedded here so a
//! thread's session is given it (`agent::thread_instructions`); agents read
//! the same file through `.agents/skills/project-wiki`, and Claude Code
//! through `.claude/skills/project-wiki`.

pub const SKILL_SOURCE: &str = include_str!("../skills/project-wiki/SKILL.md");
