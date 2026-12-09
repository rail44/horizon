//! One extension as two instances: the work side unpacks on a thread of its
//! own while the UI side answers each frame at once, deciding a key's
//! default from the copy of what the work side set.
//!
//! The guest is built first: `./run.sh` in `spikes/extension-threads`.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use spike_threads_host::{Link, Ui, compile, work};

fn component() -> PathBuf {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../target/wasm32-wasip2/release/spike_threads_guest.wasm");
    assert!(path.exists(), "the guest is not built: ./run.sh builds it");
    path
}

fn lent() -> PathBuf {
    let lent = std::env::temp_dir().join(format!("spike-threads-{}", std::process::id()));
    std::fs::create_dir_all(&lent).unwrap();
    lent
}

/// How long a frame is.
const FRAME: Duration = Duration::from_millis(16);
/// How much the work side writes, as the guest has it.
const UNPACKED: u64 = 200 << 20;

#[test]
fn the_work_side_goes_on_between_frames_and_the_ui_side_answers_from_its_copy() {
    let compiled = Arc::new(compile(&component()).unwrap());
    let link = Link::new();
    let lent = lent();
    let worker = work(compiled.clone(), link.clone(), &lent);
    let mut ui = Ui::new(&compiled, link.clone()).unwrap();

    // Nothing set yet: the key's default is not taken.
    assert!(!ui.key("esc").unwrap());

    let began = Instant::now();
    assert!(ui.key("u").unwrap());

    let mut frames = 0u32;
    let mut busy_seen = None;
    let mut taken_while_busy = 0u32;
    let mut copies_given = 0usize;
    let mut idle_at = None;
    // Frames are drawn until the UI side's copy says it is done.
    while began.elapsed() < Duration::from_secs(60) {
        let frame = Instant::now();
        copies_given += ui.frame().unwrap();
        let shown = ui.shown().unwrap();
        let taken = ui.key("esc").unwrap();
        if shown.starts_with("state busy") {
            busy_seen.get_or_insert(frames);
            // Decided during the dispatch, from the copy given this frame.
            assert!(taken, "{shown}");
            taken_while_busy += 1;
        }
        if shown == format!("state idle done {UNPACKED}") {
            assert!(!taken, "{shown}");
            idle_at = Some(began.elapsed());
            break;
        }
        frames += 1;
        std::thread::sleep(FRAME.saturating_sub(frame.elapsed()));
    }
    let idle_at = idle_at.expect("the UI side saw the work end");

    assert!(ui.key("q").unwrap());
    let ran = worker.join().unwrap().unwrap();

    let written = std::fs::metadata(lent.join("unpacked")).unwrap().len();
    assert_eq!(written, UNPACKED);
    std::fs::remove_dir_all(&lent).unwrap();

    eprintln!(
        "unpacked {} MiB; seen idle by the UI side after {idle_at:?} and {frames} frames \
         (busy first seen at frame {busy_seen:?}, esc taken in {taken_while_busy}); \
         (sends, values) {:?}, {copies_given} copies given; longest UI call {:?}; work side ran {ran:?}",
        UNPACKED >> 20,
        link.sent(),
        ui.longest,
    );
    // The UI side answered at once all along: no call waited on the work.
    assert!(ui.longest < Duration::from_millis(5), "{:?}", ui.longest);
    // The copies given are bounded by the frames, not by what was set.
    assert!(copies_given as u64 <= 2 * (u64::from(frames) + 1));
}

#[test]
fn a_message_reaches_the_work_side_without_waiting_for_a_frame() {
    let compiled = Arc::new(compile(&component()).unwrap());
    let link = Link::new();
    let lent = lent();
    let worker = work(compiled.clone(), link.clone(), &lent);
    let mut ui = Ui::new(&compiled, link.clone()).unwrap();

    let posted = Instant::now();
    assert!(ui.key("u").unwrap());
    // No frame is drawn: the work side begins on the message alone.
    let mut began = None;
    while posted.elapsed() < Duration::from_secs(10) {
        if link.latest("state").as_deref() == Some(b"busy") {
            began = Some(posted.elapsed());
            break;
        }
        std::thread::yield_now();
    }
    let began = began.expect("the work side began");
    assert!(ui.key("q").unwrap());
    worker.join().unwrap().unwrap();
    std::fs::remove_dir_all(&lent).unwrap();

    eprintln!("from the post to the work side's first set: {began:?}");
}

/// How many pairs the guest sets.
const PAIRS: u64 = 100_000;

/// Frames drawn back to back until the UI side's copy of `left` is the
/// last pair: how many, and in how many `left` and `right` differed.
fn frames_until_last_pair(ui: &mut Ui, left: &str, right: &str) -> (u32, u32) {
    let began = Instant::now();
    let (mut frames, mut apart) = (0, 0);
    while began.elapsed() < Duration::from_secs(60) {
        ui.frame().unwrap();
        let (l, r) = (ui.number(left).unwrap(), ui.number(right).unwrap());
        frames += 1;
        if l != r {
            apart += 1;
        }
        if l == PAIRS && r == PAIRS {
            return (frames, apart);
        }
    }
    panic!("the last pair never reached the UI side");
}

#[test]
fn what_the_work_side_sets_before_it_stops_to_wait_reaches_a_frame_together() {
    let compiled = Arc::new(compile(&component()).unwrap());
    let link = Link::new();
    let lent = lent();
    let worker = work(compiled.clone(), link.clone(), &lent);
    let mut ui = Ui::new(&compiled, link.clone()).unwrap();

    // Each value sent as it is set: a frame can begin between the two.
    assert!(ui.key("P").unwrap());
    let alone = frames_until_last_pair(&mut ui, "left-alone", "right-alone");
    // Sent together each time the work stops to wait.
    assert!(ui.key("p").unwrap());
    let together = frames_until_last_pair(&mut ui, "left", "right");

    assert!(ui.key("q").unwrap());
    worker.join().unwrap().unwrap();
    std::fs::remove_dir_all(&lent).unwrap();

    eprintln!(
        "{PAIRS} pairs: sent apart, {} of {} frames saw them differ; \
         sent together, {} of {}; (sends, values) {:?}",
        alone.1,
        alone.0,
        together.1,
        together.0,
        link.sent()
    );
    assert_eq!(together.1, 0);
}

#[test]
fn a_computation_that_never_waits_holds_the_work_sides_other_calls_but_can_be_ended() {
    let compiled = Arc::new(compile(&component()).unwrap());
    let link = Link::new();
    let lent = lent();

    // Unhindered, a ping is answered at once.
    let worker = work(compiled.clone(), link.clone(), &lent);
    let mut ui = Ui::new(&compiled, link.clone()).unwrap();
    link.ping();
    let began = Instant::now();
    while link.pongs.lock().unwrap().is_empty() {
        assert!(began.elapsed() < Duration::from_secs(10));
        std::thread::yield_now();
    }

    // While the work side computes, the UI side still answers, and a ping
    // waits for the computation to end.
    assert!(ui.key("c").unwrap());
    while link.latest("state").as_deref() != Some(b"crunching") {
        std::thread::yield_now();
    }
    let crunching = Instant::now();
    link.ping();
    while link.latest("state").as_deref() != Some(b"crunched") {
        ui.frame().unwrap();
        ui.key("esc").unwrap();
        std::thread::sleep(FRAME);
    }
    let crunched = crunching.elapsed();
    while link.pongs.lock().unwrap().len() < 2 {
        std::thread::yield_now();
    }
    let pongs = link.pongs.lock().unwrap().clone();

    // Ended in the middle of another.
    assert!(ui.key("c").unwrap());
    while link.latest("state").as_deref() != Some(b"crunching") {
        std::thread::yield_now();
    }
    let halted = Instant::now();
    link.halt();
    let ended = worker.join().unwrap();
    let halted = halted.elapsed();
    std::fs::remove_dir_all(&lent).unwrap();

    eprintln!(
        "pong unhindered {:?}; computed for {crunched:?}, the ping asked during it answered \
         after {:?}; longest UI call {:?}; halted in {halted:?}: {}",
        pongs[0],
        pongs[1],
        ui.longest,
        ended.as_ref().err().map(|error| format!("{error:?}")).unwrap_or_default().lines().next().unwrap_or("")
    );
    // Yielding at each tick does not let another call into the instance.
    assert!(pongs[1] > crunched / 2, "{:?} {crunched:?}", pongs[1]);
    assert!(ended.is_err(), "the work side was ended");
    assert!(halted < Duration::from_millis(100), "{halted:?}");
    assert!(ui.longest < Duration::from_millis(5), "{:?}", ui.longest);
}
