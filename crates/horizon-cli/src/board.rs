//! The `horizon board ...` subcommand family over `horizon-board`. Reads
//! fold the project's event log here; writes are handed to the board's one
//! writer in the running Horizon (`through`), and `watch` follows the file.
//!
//! Intercepted in [`crate::run`] *before* [`crate::cli::parse`] because the
//! board's own flags (`--body`, `--after`, `--before`, `--top`, `--status`,
//! `--author`, `--as`) would be rejected by the global flag parser's
//! "unrecognized flag" guard.

mod options;
pub(crate) mod through;

use std::io::Write;

use options::Options;

use horizon_board::{Item, ListResult, Position, Store, StoreError, tree_order};

/// If `args[0]` is `"board"`, dispatches the board subcommand family and
/// returns `Some(exit_code)`. Returns `None` when this isn't a board
/// invocation, so [`crate::run`] falls through to the normal pipeline.
pub fn try_run(
    args: &[String],
    socket: &std::path::Path,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> Option<u8> {
    if args.first().map(String::as_str) != Some("board") {
        return None;
    }
    let rest = &args[1..];
    Some(run_board(rest, socket, stdout, stderr))
}

const BOARD_USAGE: &str = "Usage: horizon board <command> [options]
  add <title> [--body <text>] [--parent <id>] [--top | --before <id> | --after <id>]
  list [--status <text>] [--all] [--top] [--json]
  show <id> [--json]
  comment <id> --author <author> <text>
  set-status <id> <free-form-state>
  close <id> [--status <text>] | reopen <id> [--status <text>]
  dependencies <id> [prerequisite-id ...]
  parent <id> <parent-id | none>
  edit <id> [--title <text>] [--body <text>]
  move <id> [--top | --before <id> | --after <id>]
  watch [--since <seq>]
";

fn run_board(
    args: &[String],
    socket: &std::path::Path,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> u8 {
    let Some(command) = args.first() else {
        let _ = writeln!(stdout, "{BOARD_USAGE}");
        return 0;
    };
    let options = match Options::parse(&args[1..]) {
        Ok(options) => options,
        Err(message) => {
            let _ = writeln!(stderr, "error: {message}");
            return 2;
        }
    };

    let directory = std::env::current_dir().map_err(StoreError::Io);
    let store = match directory.and_then(|directory| through::store_for(&directory, socket)) {
        Ok(s) => s,
        Err(e) => {
            let _ = writeln!(stderr, "error: {e}");
            return 1;
        }
    };

    // The board write methods are async. The CLI is a plain synchronous
    // process, so this is the one place that owns a tokio runtime —
    // `block_on` here is safe because no outer runtime exists. Reads
    // (`list`/`show`) stay synchronous file folds.
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            let _ = writeln!(stderr, "error: {e}");
            return 1;
        }
    };
    let result = runtime.block_on(dispatch(command, &options, &store, stdout));

    if let Err(e) = result {
        let _ = writeln!(stderr, "error: {e}");
        return 1;
    }
    0
}

async fn dispatch(
    command: &str,
    options: &Options,
    store: &Store,
    stdout: &mut impl Write,
) -> Result<(), String> {
    let Options {
        positionals,
        body,
        title,
        parent,
        after,
        before,
        top,
        status,
        author,
        since,
        json,
        all,
    } = options;
    let (top, json, all) = (*top, *json, *all);
    match command {
        "add" => {
            let title = positionals
                .first()
                .ok_or_else(|| "add requires a <title>".to_string())?;
            let parent_id = parent
                .as_deref()
                .map(parse_id)
                .transpose()
                .map_err(|e| e.to_string())?;
            let pos = resolve_position(top, after.as_deref(), before.as_deref())?;
            let item = store
                .add(title, body.as_deref().unwrap_or(""), parent_id, pos)
                .await
                .map_err(|e| e.to_string())?;
            if json {
                print_item_json(stdout, &item);
            } else {
                print_item_line(stdout, &item, 0);
            }
            Ok(())
        }
        "list" => {
            let result = store
                .list(status.as_deref(), all)
                .map_err(|e| e.to_string())?;
            if json {
                print_list_json(stdout, &result);
            } else {
                print_list_human(stdout, &result, top);
            }
            Ok(())
        }
        "show" => {
            let id = parse_id(
                positionals
                    .first()
                    .ok_or_else(|| "show requires an <id>".to_string())?,
            )
            .map_err(|e| e.to_string())?;
            match store.show(id).map_err(|e| e.to_string())? {
                Some(item) => {
                    if json {
                        print_item_json(stdout, &item);
                    } else {
                        print_item_full(stdout, &item);
                    }
                    Ok(())
                }
                None => Err(format!("item {id} not found")),
            }
        }
        "comment" => {
            let id = parse_id(
                positionals
                    .first()
                    .ok_or_else(|| "comment requires an <id>".to_string())?,
            )
            .map_err(|e| e.to_string())?;
            let text = positionals
                .get(1)
                .ok_or_else(|| "comment requires <text>".to_string())?;
            let author = author
                .as_deref()
                .ok_or_else(|| "comment requires --author".to_string())?;
            store
                .comment(id, author, text)
                .await
                .map_err(|e| e.to_string())?;
            let _ = writeln!(stdout, "Comment added to item {id}");
            Ok(())
        }
        "edit" => {
            let id = parse_id(
                positionals
                    .first()
                    .ok_or_else(|| "edit requires an <id>".to_string())?,
            )
            .map_err(|e| e.to_string())?;
            if title.is_none() && body.is_none() {
                return Err("edit requires at least one of --title / --body".to_string());
            }
            store
                .edit(id, title.clone(), body.clone())
                .await
                .map_err(|e| e.to_string())?;
            if let Some(t) = title {
                let _ = writeln!(stdout, "Item {id} -> title: {t}");
            }
            if let Some(b) = body {
                let _ = writeln!(stdout, "Item {id} -> body updated ({} chars)", b.len());
            }
            Ok(())
        }
        "set-status" => {
            let id = parse_id(
                positionals
                    .first()
                    .ok_or_else(|| "set-status requires an <id>".to_string())?,
            )
            .map_err(|e| e.to_string())?;
            let s = positionals
                .get(1)
                .ok_or_else(|| "set-status requires a <status>".to_string())?;
            store.set_status(id, s).await.map_err(|e| e.to_string())?;
            let _ = writeln!(stdout, "Item {id} -> status: {s}");
            Ok(())
        }
        "close" | "reopen" => {
            let id = parse_id(positionals.first().ok_or("task id required")?)
                .map_err(|e| e.to_string())?;
            store
                .set_closed(id, command == "close", status.as_deref())
                .await
                .map_err(|e| e.to_string())?;
            Ok(())
        }
        "dependencies" => {
            let id = parse_id(positionals.first().ok_or("task id required")?)
                .map_err(|e| e.to_string())?;
            let dependencies = positionals[1..]
                .iter()
                .map(|s| parse_id(s).map_err(|e| e.to_string()))
                .collect::<Result<Vec<_>, _>>()?;
            store
                .set_dependencies(id, dependencies)
                .await
                .map_err(|e| e.to_string())?;
            Ok(())
        }
        "parent" => {
            let id = parse_id(positionals.first().ok_or("task id required")?)
                .map_err(|e| e.to_string())?;
            let parent = positionals
                .get(1)
                .filter(|s| s.as_str() != "none")
                .map(|s| parse_id(s).map_err(|e| e.to_string()))
                .transpose()?;
            store
                .set_parent(
                    id,
                    parent,
                    resolve_position(top, after.as_deref(), before.as_deref())?,
                )
                .await
                .map_err(|e| e.to_string())?;
            Ok(())
        }
        "move" => {
            let id = parse_id(
                positionals
                    .first()
                    .ok_or_else(|| "move requires an <id>".to_string())?,
            )
            .map_err(|e| e.to_string())?;
            let pos = resolve_position(top, after.as_deref(), before.as_deref())?;
            let rank = store.move_item(id, pos).await.map_err(|e| e.to_string())?;
            let _ = writeln!(stdout, "Item {id} -> rank: {rank}");
            Ok(())
        }
        "watch" => {
            let since_seq = since
                .as_deref()
                .map(|s| {
                    s.parse::<u64>()
                        .map_err(|_| format!("--since must be a number, got: {s}"))
                })
                .transpose()?;
            watch(store, since_seq, stdout)
        }
        other => Err(format!("unknown board command: {other}\n\n{BOARD_USAGE}")),
    }
}

/// How often `watch` looks at the file.
const WATCHED_EVERY: std::time::Duration = std::time::Duration::from_millis(200);

/// Writes a line `{"log":"board","seq":N}` for the event log as it stands,
/// then one for each line appended to it (those after `since` first, when
/// it is given), until the output is gone.
fn watch(store: &Store, since: Option<u64>, stdout: &mut impl Write) -> Result<(), String> {
    let seq = || -> Result<u64, String> {
        let report = store.events().map_err(|e| e.to_string())?;
        Ok(report.line_count)
    };
    let poke = |stdout: &mut dyn Write, seq: u64| {
        let line = serde_json::json!({"log": "board", "seq": seq});
        writeln!(stdout, "{line}")
            .and_then(|()| stdout.flush())
            .is_ok()
    };
    let mut seen = seq()?;
    if !poke(stdout, seen) {
        return Ok(());
    }
    let mut told = since.unwrap_or(seen).min(seen);
    loop {
        for next in told + 1..=seen {
            if !poke(stdout, next) {
                return Ok(()); // broken pipe (e.g. jq exited)
            }
        }
        told = seen;
        std::thread::sleep(WATCHED_EVERY);
        seen = seq()?;
    }
}

fn parse_id(s: &str) -> Result<u64, StoreError> {
    s.parse::<u64>().map_err(|_| StoreError::ItemNotFound(0))
}

fn resolve_position(
    top: bool,
    after: Option<&str>,
    before: Option<&str>,
) -> Result<Position, String> {
    let count = [top, after.is_some(), before.is_some()]
        .iter()
        .filter(|&&b| b)
        .count();
    if count > 1 {
        return Err("specify at most one of --top, --after, --before".to_string());
    }
    if top {
        Ok(Position::Top)
    } else if let Some(id) = after {
        Ok(Position::After(parse_id(id).map_err(|e| e.to_string())?))
    } else if let Some(id) = before {
        Ok(Position::Before(parse_id(id).map_err(|e| e.to_string())?))
    } else {
        Ok(Position::Bottom)
    }
}

// -- output formatting ------------------------------------------------

/// A status as an item's lines show it: its word, or a dash when it has
/// none.
fn status_display(item: &Item) -> &str {
    if item.status.is_empty() {
        "—"
    } else {
        &item.status
    }
}

/// An item on one line: its id, status and title, indented by `depth` levels
/// (two spaces each) for the tree view.
fn print_item_line(stdout: &mut impl Write, item: &Item, depth: usize) {
    let indent = "  ".repeat(depth);
    let _ = writeln!(
        stdout,
        "{indent}#{:<3} [{:<12}] {}",
        item.id,
        status_display(item),
        item.title
    );
}

/// An item as one line of JSON.
fn print_item_json(stdout: &mut impl Write, item: &Item) {
    let _ = writeln!(
        stdout,
        "{}",
        serde_json::to_string(&item_json(item)).unwrap()
    );
}

fn print_item_full(stdout: &mut impl Write, item: &Item) {
    let _ = writeln!(stdout, "Item #{}", item.id);
    let _ = writeln!(stdout, "  title:    {}", item.title);
    let _ = writeln!(stdout, "  status:   {}", status_display(item));
    let _ = writeln!(stdout, "  rank:     {}", item.rank);
    let _ = writeln!(stdout, "  is_closed: {}", item.is_closed);
    if let Some(p) = item.parent {
        let _ = writeln!(stdout, "  parent:   #{p}");
    }
    if !item.depends_on.is_empty() {
        let _ = writeln!(stdout, "  depends:  {:?}", item.depends_on);
    }
    if !item.body.is_empty() {
        let _ = writeln!(stdout, "  body:");
        for line in item.body.lines() {
            let _ = writeln!(stdout, "    {line}");
        }
    }
    if !item.comments.is_empty() {
        let _ = writeln!(stdout, "  comments:");
        for c in &item.comments {
            let _ = writeln!(
                stdout,
                "    [{}] {}: {}",
                c.at.map(|at| at.to_string())
                    .unwrap_or_else(|| "unknown time".into()),
                c.author,
                c.text
            );
        }
    }
}

fn print_list_human(stdout: &mut impl Write, result: &ListResult, top: bool) {
    if result.items.is_empty() {
        let _ = writeln!(stdout, "(no items)");
    } else {
        for (item, depth) in tree_order(&result.items, top) {
            print_item_line(stdout, item, depth);
        }
    }
    if !result.statuses.is_empty() {
        let _ = writeln!(stdout, "\nStatuses: {}", result.statuses.join(", "));
    }
    if let Some(skipped) = &result.skipped {
        let _ = writeln!(stdout, "\nWarning: {skipped}");
    }
}

fn print_list_json(stdout: &mut impl Write, result: &ListResult) {
    let items: Vec<_> = result.items.iter().map(item_json).collect();
    let body = serde_json::json!({
        "items": items,
        "statuses": result.statuses,
        "skipped": result.skipped,
    });
    let _ = writeln!(stdout, "{}", serde_json::to_string_pretty(&body).unwrap());
}

fn item_json(item: &Item) -> serde_json::Value {
    serde_json::to_value(item).expect("item serialization")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: u64, status: &str, title: &str) -> Item {
        Item {
            id,
            status: status.to_string(),
            title: title.to_string(),
            ..Item::default()
        }
    }

    #[test]
    fn an_item_line_says_its_id_status_and_title_indented_by_its_depth() {
        let mut stdout = Vec::new();
        print_item_line(&mut stdout, &item(7, "", "a task"), 0);
        print_item_line(&mut stdout, &item(7, "ready", "a task"), 1);
        assert_eq!(
            String::from_utf8(stdout).unwrap(),
            "#7   [—           ] a task\n  #7   [ready       ] a task\n"
        );
    }
}
