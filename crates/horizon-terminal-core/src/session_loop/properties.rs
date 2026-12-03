//! What a view is sent of a terminal, over generated sessions: a view
//! that asks, takes in what it is sent at its own pace, stops and asks
//! again, while the terminal writes, little or a flood, and time passes.
//! The stream is driven as the loop drives it, with a time of the test's.

use ephyra::{Arbitrary, Gen, GenExt, gens};

use super::*;

/// One thing that happens to a session.
#[derive(Clone, Debug, PartialEq, ephyra::Arbitrary)]
enum Step {
    /// The view asks for the terminal.
    Want,
    /// The view stops.
    Stop,
    /// The view says it took in what it was sent, all of it or half.
    Taken { all: bool },
    /// The terminal writes lines; a flood is more than the view may be
    /// sent ahead.
    Write {
        #[ephyra(gen = gens::int(1u16..=40))]
        lines: u16,
        flood: bool,
    },
    /// Time passes.
    Wait {
        #[ephyra(gen = gens::int(1u16..=400))]
        millis: u16,
    },
    /// A synchronized update the terminal held is let go.
    Released,
    /// The terminal is given another size.
    Resized { wide: bool },
}

fn steps() -> impl Gen<Value = Vec<Step>> {
    let flooded = |steps: &Vec<Step>| {
        steps
            .iter()
            .filter(|step| matches!(step, Step::Write { flood: true, .. }))
            .count()
            <= 3
    };
    gens::vec(Step::arbitrary())
        .len(0..=30)
        .filter("at most three floods", flooded)
}

/// What the view has: the terminal it made of what it was sent, and what
/// it has counted.
struct View {
    terminal: Option<TerminalCore>,
    /// A state being sent in pieces.
    piece: Vec<u8>,
    /// Output bytes it was sent since its last state, and how many of them
    /// it said it took in.
    sent: u64,
    taken: u64,
    /// Output it had not taken in when its last state came.
    untaken_at_state: u64,
}

impl View {
    /// Takes in what it was sent; whether a whole state came.
    fn receive(&mut self, update: TerminalUpdate) -> Result<bool, String> {
        match update {
            TerminalUpdate::State { bytes, more } => {
                self.piece.extend_from_slice(&bytes);
                if more {
                    return Ok(false);
                }
                let state = std::mem::take(&mut self.piece);
                self.terminal =
                    Some(TerminalCore::from_state(&state).ok_or("a state that cannot be read")?);
                self.untaken_at_state = self.sent - self.taken;
                (self.sent, self.taken) = (0, 0);
                Ok(true)
            }
            TerminalUpdate::Output(bytes) => {
                let terminal = (self.terminal.as_mut()).ok_or("output before any state")?;
                terminal.write_vt(&bytes);
                self.sent += bytes.len() as u64;
                Ok(false)
            }
            TerminalUpdate::Resized(size) => {
                if let Some(terminal) = &mut self.terminal {
                    terminal.resize(size);
                }
                Ok(false)
            }
            _ => Ok(false),
        }
    }
}

/// Plays `steps` through a stream as the loop does, a view taking in what
/// it is sent, and has `check` look after each.
fn play(
    steps: &[Step],
    mut check: impl FnMut(&Step, &Played) -> Result<(), String>,
) -> Result<Played, String> {
    let start = Instant::now();
    let mut played = Played {
        now: start,
        core: TerminalCore::new(TerminalSize::new(40, 10)),
        stream: Stream::default(),
        view: View {
            terminal: None,
            piece: Vec::new(),
            sent: 0,
            taken: 0,
            untaken_at_state: 0,
        },
        owes_whole: false,
        wanted: false,
        last_write: None,
        received: Vec::new(),
        largest_write: 0,
        whole_states: Vec::new(),
    };
    let (update_tx, update_rx) = crossbeam_channel::unbounded();
    let mut written = 0usize;
    for step in steps {
        played.received.clear();
        let mut paid = false;
        match *step {
            Step::Want => {
                played.wanted = true;
                (played.stream).said(
                    StreamCommand::Want,
                    played.now,
                    &mut played.core,
                    &update_tx,
                );
            }
            Step::Stop => {
                played.wanted = false;
                played.view = View {
                    terminal: None,
                    piece: Vec::new(),
                    sent: 0,
                    taken: 0,
                    untaken_at_state: 0,
                };
                (played.stream).said(
                    StreamCommand::Stop,
                    played.now,
                    &mut played.core,
                    &update_tx,
                );
            }
            Step::Taken { all } => {
                let untaken = played.view.sent - played.view.taken;
                let taken = if all { untaken } else { untaken / 2 };
                played.view.taken += taken;
                (played.stream).said(
                    StreamCommand::Taken(taken),
                    played.now,
                    &mut played.core,
                    &update_tx,
                );
            }
            Step::Write { lines, flood } => {
                // (A flood is more than the view may be sent ahead.)
                let lines = if flood { 200_000 } else { usize::from(lines) };
                let mut bytes = Vec::new();
                for _ in 0..lines {
                    written += 1;
                    bytes.extend_from_slice(format!("line {written}\r\n").as_bytes());
                }
                played.largest_write = played.largest_write.max(bytes.len() as u64);
                played.last_write = Some(played.now);
                let mut events = played.core.write_vt(&bytes);
                (played.stream).wrote(std::mem::take(&mut events.output), played.now, &update_tx);
            }
            Step::Wait { millis } => {
                played.now += Duration::from_millis(u64::from(millis));
                // The loop's timer, once it is due: it is set again after.
                if (played.stream.owed_at()).is_some_and(|at| at <= played.now) {
                    played.stream.pay(played.now, &mut played.core, &update_tx);
                    paid = true;
                }
            }
            Step::Released => played.stream.released(&update_tx),
            Step::Resized { wide } => {
                let size = TerminalSize::new(if wide { 60 } else { 40 }, 10);
                played.core.resize(size);
                played.stream.resized(size, &update_tx);
            }
        }
        while let Ok(update) = update_rx.try_recv() {
            played.received.push(update.clone());
            if played.view.receive(update)? {
                // A state that answers its asking is whole; one that comes
                // as the view caught up is the screen's part, which owes
                // the whole one; the timer's pays it.
                match step {
                    Step::Want => played.owes_whole = false,
                    Step::Taken { .. } => played.owes_whole = true,
                    _ if paid => {
                        played.owes_whole = false;
                        let untaken = played.view.untaken_at_state;
                        let whole = (played.now, untaken, played.last_write);
                        played.whole_states.push(whole);
                    }
                    _ => {}
                }
            }
        }
        if *step == Step::Stop {
            played.owes_whole = false;
        }
        check(step, &played)?;
    }
    Ok(played)
}

/// A session played so far.
struct Played {
    now: Instant,
    core: TerminalCore,
    stream: Stream,
    view: View,
    /// Whether the view has asked and not stopped since.
    wanted: bool,
    /// When the terminal last wrote.
    last_write: Option<Instant>,
    /// What the view was sent at the last step.
    received: Vec<TerminalUpdate>,
    largest_write: u64,
    /// When a whole state came by the loop's timer, what output the view
    /// had not taken in then, and when the terminal had last written.
    whole_states: Vec<(Instant, u64, Option<Instant>)>,
    /// The view was sent the screen's part and not the whole state since.
    owes_whole: bool,
}

/// A view that asked has, once it has taken in all it was sent and the
/// output has calmed, the terminal's own screen; a view that did not is
/// sent nothing.
#[ephyra::test(gen = steps(), tests = 300)]
fn a_view_that_takes_in_what_it_is_sent_has_the_terminals_screen(
    steps: Vec<Step>,
) -> Result<(), String> {
    let mut steps = steps;
    // In the end it takes in all it was sent, and the output calms.
    steps.extend([
        Step::Taken { all: true },
        Step::Wait { millis: 400 },
        Step::Taken { all: true },
        Step::Wait { millis: 400 },
    ]);
    let played = play(&steps, |_, _| Ok(()))?;
    if !played.wanted {
        return Ok(());
    }
    let view = (played.view.terminal.as_ref()).ok_or("a view that asked has no terminal")?;
    if played.owes_whole {
        return Err("the whole state never came after the screen's part".into());
    }
    if view.size() != played.core.size() {
        return Err(format!(
            "a view of {:?}, not {:?}",
            view.size(),
            played.core.size()
        ));
    }
    let (seen, own) = (view.snapshot_text(), played.core.snapshot_text());
    match seen == own {
        true => Ok(()),
        false => Err(format!("the view shows\n{seen}\nnot\n{own}")),
    }
}

/// A view is sent nothing before it asks and after it stops; asking, it
/// is sent the state first; and it is never sent more output than it may
/// be ahead and one write.
#[ephyra::test(gen = steps(), tests = 300)]
fn a_view_is_sent_only_what_it_asked_and_never_too_far_ahead(
    steps: Vec<Step>,
) -> Result<(), String> {
    play(&steps, |step, played| {
        if !played.wanted && !played.received.is_empty() {
            return Err(format!(
                "{:?} sent to a view that did not ask",
                played.received
            ));
        }
        if *step == Step::Want
            && !matches!(played.received.first(), Some(TerminalUpdate::State { .. }))
        {
            return Err(format!("{:?} when it asked", played.received.first()));
        }
        let ahead = played.view.sent - played.view.taken;
        if ahead > STREAM_AHEAD + played.largest_write {
            return Err(format!("{ahead} bytes ahead"));
        }
        Ok(())
    })
    .map(|_| ())
}

/// The whole state the timer sends comes once the output has been calm
/// for [`CALM`], to a view that has taken in all it was sent.
#[ephyra::test(gen = steps(), tests = 300)]
fn the_whole_state_comes_once_the_output_has_calmed(steps: Vec<Step>) -> Result<(), String> {
    let played = play(&steps, |_, _| Ok(()))?;
    for &(sent, untaken, wrote) in &played.whole_states {
        if untaken > 0 {
            return Err(format!("a whole state with {untaken} bytes not taken in"));
        }
        if let Some(wrote) = wrote
            && sent < wrote + CALM
        {
            return Err(format!("a whole state {:?} after a write", sent - wrote));
        }
    }
    Ok(())
}

/// What the PTY says, as it reaches the loop: text, or a question the
/// terminal answers, which a read may cut in two.
#[derive(Clone, Copy, Debug, PartialEq, ephyra::Arbitrary)]
enum Said {
    Text,
    /// The background color asked (`OSC 11;?`), ended by BEL or by ST.
    Background {
        st: bool,
        cut: bool,
    },
    /// The terminal's status asked (`CSI 5 n`).
    Status {
        cut: bool,
    },
}

/// What the terminal answers to a question.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Answer {
    Background,
    Status,
}

impl Answer {
    fn is(self, bytes: &[u8]) -> bool {
        match self {
            Self::Background => bytes.starts_with(b"\x1b]11;rgb:"),
            Self::Status => bytes == b"\x1b[0n",
        }
    }
}

impl Said {
    /// The chunks it reaches the loop in, each with what the terminal
    /// answers once that chunk is read.
    fn chunks(self) -> Vec<(Vec<u8>, Option<Answer>)> {
        let (bytes, answer, cut): (&[u8], Answer, bool) = match self {
            Self::Text => return vec![(b"ab\r\n".to_vec(), None)],
            Self::Background { st: false, cut } => (b"\x1b]11;?\x07", Answer::Background, cut),
            Self::Background { st: true, cut } => (b"\x1b]11;?\x1b\\", Answer::Background, cut),
            Self::Status { cut } => (b"\x1b[5n", Answer::Status, cut),
        };
        match cut {
            false => vec![(bytes.to_vec(), Some(answer))],
            true => vec![
                (bytes[..3].to_vec(), None),
                (bytes[3..].to_vec(), Some(answer)),
            ],
        }
    }
}

/// The PTY says something, or a client's keystroke comes.
#[derive(Clone, Debug, PartialEq, ephyra::Arbitrary)]
enum Turn {
    Output {
        #[ephyra(gen = gens::vec(Said::arbitrary()).len(1..=8))]
        said: Vec<Said>,
    },
    Key,
}

/// A client's keystroke is written once what the PTY said before it is
/// answered, up to [`PTY_DRAIN_BUDGET`] chunks of it: more than that waits
/// for the loop, as a flood is not to keep the keys back. What the PTY
/// said is answered in the order it was said.
#[ephyra::test(gen = gens::vec(Turn::arbitrary()).len(1..=12), tests = 2_000)]
fn a_keystroke_is_written_after_the_answers_to_what_the_pty_said_before_it(
    turns: Vec<Turn>,
) -> Result<(), String> {
    let (pty_tx, pty_rx) = crossbeam_channel::unbounded();
    let (to_pty, written) = crossbeam_channel::unbounded();
    let (update_tx, _updates) = crossbeam_channel::unbounded();
    let mut core = TerminalCore::new(TerminalSize::new(20, 10));
    let mut sync_flush_rx = crossbeam_channel::never();
    let mut stream = Stream::default();
    // What the loop has not read yet, with what each chunk is answered.
    let mut unread = std::collections::VecDeque::new();
    for (at, turn) in turns.iter().enumerate() {
        match turn {
            Turn::Output { said } => {
                for (bytes, answer) in said.iter().flat_map(|said| said.chunks()) {
                    pty_tx.send(bytes).unwrap();
                    unread.push_back(answer);
                }
            }
            Turn::Key => {
                let key = format!("key {at}").into_bytes();
                let going = forward_input(
                    &mut core,
                    &pty_rx,
                    &to_pty,
                    &update_tx,
                    &mut sync_flush_rx,
                    &mut stream,
                    key.clone(),
                );
                if !going {
                    return Err(format!("turn {at}: the PTY is gone"));
                }
                let read = unread.len().min(PTY_DRAIN_BUDGET);
                let answers: Vec<Answer> = unread.drain(..read).flatten().collect();
                let came: Vec<Vec<u8>> = written.try_iter().collect();
                let (last, before) = came.split_last().ok_or(format!("turn {at}: nothing"))?;
                let answered = before.len() == answers.len()
                    && answers
                        .iter()
                        .zip(before)
                        .all(|(answer, bytes)| answer.is(bytes));
                if !answered || *last != key {
                    return Err(format!("turn {at}: {came:?} for {answers:?} then the key"));
                }
                if pty_rx.len() != unread.len() {
                    return Err(format!(
                        "turn {at}: {} chunks unread, not {}",
                        pty_rx.len(),
                        unread.len()
                    ));
                }
            }
        }
    }
    Ok(())
}
