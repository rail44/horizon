//! What the composer offers of the agent's slash commands while a prompt
//! begins with `/`: the commands whose names hold what follows it, and
//! what picking one puts in the composer.

use super::SlashCommand;

/// What follows the `/` a prompt begins with, while it is a command's
/// name being typed: up to the first space, after which what is typed is
/// the command's input (a name has no whitespace).
pub fn typed_name(typed: &str) -> Option<&str> {
    let name = typed.strip_prefix('/')?;
    (!name.contains(char::is_whitespace)).then_some(name)
}

/// The commands whose names hold `typed`, as case goes unminded: those
/// that begin with it first, each kind in the order the agent gave them.
pub fn matching(commands: &[SlashCommand], typed: &str) -> Vec<SlashCommand> {
    let typed = typed.to_lowercase();
    let (mut first, rest): (Vec<_>, Vec<_>) = (commands.iter())
        .filter_map(|command| {
            let name = command.name.to_lowercase();
            name.contains(&typed)
                .then(|| (name.starts_with(&typed), command.clone()))
        })
        .partition(|(begins, _)| *begins);
    first.extend(rest);
    first.into_iter().map(|(_, command)| command).collect()
}

/// What the composer holds once `command` is picked: its name, and the
/// space after which what it takes is typed.
pub fn completed(command: &SlashCommand) -> String {
    format!("/{} ", command.name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(name: &str) -> SlashCommand {
        SlashCommand {
            name: name.to_string(),
            description: String::new(),
        }
    }

    fn names(commands: Vec<SlashCommand>) -> Vec<String> {
        commands.into_iter().map(|command| command.name).collect()
    }

    #[test]
    fn a_name_is_typed_from_a_leading_slash_up_to_a_space() {
        assert_eq!(typed_name("/"), Some(""));
        assert_eq!(typed_name("/rev"), Some("rev"));
        assert_eq!(typed_name("/review "), None);
        assert_eq!(typed_name("/review\nmore"), None);
        assert_eq!(typed_name("rev"), None);
        assert_eq!(typed_name(" /rev"), None);
        assert_eq!(typed_name(""), None);
    }

    #[test]
    fn names_that_begin_with_what_is_typed_come_before_those_that_hold_it() {
        let commands = [
            command("compact"),
            command("Plan"),
            command("explain"),
            command("planner"),
        ];
        assert_eq!(
            names(matching(&commands, "pla")),
            ["Plan", "planner", "explain"]
        );
        assert_eq!(names(matching(&commands, "")).len(), 4);
        assert!(matching(&commands, "zzz").is_empty());
    }

    #[test]
    fn picking_a_command_leaves_its_name_and_a_space() {
        assert_eq!(completed(&command("review")), "/review ");
        assert_eq!(typed_name(&completed(&command("review"))), None);
    }
}
