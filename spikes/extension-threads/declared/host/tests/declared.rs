//! The UI thread decides input at once from what the extension declared,
//! and never waits for it, even while it computes.
//!
//! The guest is built first: `./run.sh` in `spikes/extension-threads`.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use spike_declared_host::{Laid, Shell};

fn component() -> PathBuf {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/wasm32-wasip2/release/spike_declared_guest.wasm");
    assert!(path.exists(), "the guest is not built: ./run.sh builds it");
    path
}

/// How long a frame is.
const FRAME: Duration = Duration::from_millis(16);

/// Frames until `until` holds: how many, and the longest. Each frame,
/// `each` sees the shell.
fn frames(
    shell: &mut Shell,
    until: impl Fn(&Shell) -> bool,
    mut each: impl FnMut(&Shell),
) -> (u32, Duration) {
    let began = Instant::now();
    let (mut frames, mut longest) = (0, Duration::ZERO);
    loop {
        let frame = Instant::now();
        longest = longest.max(shell.frame().took);
        frames += 1;
        each(shell);
        if until(shell) {
            return (frames, longest);
        }
        assert!(began.elapsed() < Duration::from_secs(30), "never");
        std::thread::sleep(FRAME.saturating_sub(frame.elapsed()));
    }
}

fn shown(shell: &Shell, name: &str) -> Option<Laid> {
    (shell.attr(name, "hidden").as_deref() != Some("true"))
        .then(|| shell.laid(name))
        .flatten()
}

/// Whether the list, where shown, is above the button it opens from.
fn above_where_shown(shell: &Shell) -> bool {
    match (shown(shell, "list"), shell.laid("trigger")) {
        (Some(list), Some(trigger)) => list.top + list.height <= trigger.top,
        _ => true,
    }
}

#[test]
fn input_is_decided_at_once_from_what_was_declared_while_the_extension_computes() {
    let mut shell = Shell::new(&component()).unwrap();
    frames(&mut shell, |shell| shell.named("page").is_some(), |_| {});
    shell.focus("page");

    // Taken by a key the page always takes: the extension computes.
    let crunch = shell.key("c", Some('c'));
    assert!(crunch.prevented && crunch.binding.as_deref() == Some("crunch"));

    let mut decisions = Vec::new();
    // Shut is taken only while the menu is open, and it is not.
    let esc = shell.key("esc", None);
    assert!(!esc.prevented, "{esc:?}");
    decisions.push(esc.took);
    // A character on the page moves the keys to the field, and goes in.
    for (key, character) in [("x", 'x'), ("y", 'y'), ("z", 'z')] {
        let typed = shell.key(key, Some(character));
        assert!(!typed.prevented, "{typed:?}");
        decisions.push(typed.took);
    }
    assert_eq!(shell.focused().as_deref(), Some("field"));
    assert_eq!(shell.attr("field", "value").as_deref(), Some("xyz"));
    // A press on the button does not move the keys to it.
    for kind in ["pointerdown", "click"] {
        let pressed = shell.pointer(kind, "trigger");
        assert!(pressed.prevented, "{kind}: {pressed:?}");
        decisions.push(pressed.took);
    }

    // Frames go on while the extension computes; the click it was told of
    // opens the menu once it is done, placed above in the first frame it
    // is shown.
    let began = Instant::now();
    let mut below = 0;
    let (waited, longest_frame) = frames(
        &mut shell,
        |shell| shown(shell, "list").is_some(),
        |shell| {
            if !above_where_shown(shell) {
                below += 1;
            }
        },
    );
    let computed = began.elapsed();
    assert_eq!(below, 0, "a frame showed the list below, past the page");
    assert!(shell.text("page").is_some());
    assert!(shell.taken("esc"), "shut is taken once the menu is open");

    let longest = decisions.iter().max().unwrap();
    eprintln!(
        "while the extension computed ({computed:?}, {waited} frames, the longest {longest_frame:?}): \
         longest decision {longest:?}; \
         the list first shown at top {:?} above the button at {:?}; typed {:?}",
        shown(&shell, "list").unwrap().top,
        shell.laid("trigger").unwrap().top,
        shell.attr("page", "data-typed"),
    );
    assert!(*longest < Duration::from_millis(1), "{longest:?}");
}

#[test]
fn a_key_taken_on_a_condition_is_taken_until_the_extension_sends_otherwise() {
    let mut shell = Shell::new(&component()).unwrap();
    frames(&mut shell, |shell| shell.named("page").is_some(), |_| {});
    shell.focus("page");
    shell.pointer("click", "trigger");
    let (opened, _) = frames(&mut shell, |shell| shell.taken("esc"), |_| {});

    // Two presses before the extension has run the first: the second is
    // taken too, by what was last declared.
    let first = shell.key("esc", None);
    let second = shell.key("esc", None);
    let (shut, _) = frames(&mut shell, |shell| !shell.taken("esc"), |_| {});
    let third = shell.key("esc", None);

    eprintln!(
        "esc taken {opened} frames after the click; pressed twice at once: {}, {}; \
         no longer taken {shut} frames later; then {}",
        first.prevented, second.prevented, third.prevented
    );
    assert!(first.prevented);
    assert!(second.prevented, "taken by what was last declared");
    assert!(!third.prevented);
    assert_eq!(shown(&shell, "list"), None);
}
