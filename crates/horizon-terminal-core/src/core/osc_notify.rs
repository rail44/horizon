//! Streaming extraction of desktop-notification OSC sequences from the
//! raw PTY byte stream, ahead of the engine.
//!
//! Terminal apps post notifications two ways:
//!
//! - OSC 9 (iTerm2's Growl-style hook): `ESC ] 9 ; <body> (BEL | ESC \)`
//! - OSC 777 `notify` (rxvt-unicode's): `ESC ] 777 ; notify ; <title> ; <body> (BEL | ESC \)`
//!
//! A program's report of its own state, OSC 7501 (`core::program_status`),
//! is taken off the stream here too: it is no notification, but it is lost
//! in the same way.
//!
//! The scanner below runs in front of the engine in
//! [`TerminalCore::write_vt`]: it removes exactly these sequences from the
//! byte stream (every other byte passes through untouched, byte-for-byte,
//! so title/clipboard/color handling and the screen see what they always
//! saw) and hands the parsed [`TerminalNotification`]s back alongside the
//! engine's own events. (The engine has a desktop-notification callback
//! of its own; the core leaves it unset, and reads both codes here.)
//!
//! The scan is a real state machine, not a byte search, because the PTY is
//! a byte stream, not a message stream: a sequence can be split across two
//! `write_vt` calls at any offset (`read_pty` cuts on 64 KiB read
//! boundaries, and a writer can flush mid-sequence). The scanner keeps the
//! still-incomplete tail across calls — both in pass-through state (an
//! `ESC ]` prefix not yet long enough to classify) and while capturing a
//! payload (until BEL or ST arrives).
//!
//! Deliberate limits:
//!
//! - Any OSC 777 is swallowed, but
//!   only payloads whose first token is `notify` (case-insensitively,
//!   rxvt's spelling) become notifications.
//! - Any OSC 9 payload is taken as the body wholesale, except ConEmu's
//!   progress report (`9;4;<state>;<percent>`), which is swallowed without
//!   a notification. Progress-bar tools on every platform emit it on each
//!   update, so taking it as a body would post one notification per tick.
//!   ConEmu's other OSC 9 subcommands are not discriminated.
//! - A payload that outgrows [`PAYLOAD_CAP`] before its terminator shows
//!   up is emitted truncated once and the remainder is swallowed until a
//!   terminator eventually arrives — bounding memory on a hostile or
//!   buggy stream that never terminates it.
//! - An `ESC` inside a payload that is *not* followed by `\` is treated as
//!   payload content (the scan keeps looking for BEL/ST): a malformed
//!   real-world sequence stays one notification instead of turning into a
//!   resync puzzle.

use super::program_status::{self, Message};
use crate::contract::TerminalNotification;

/// Cap on one notification payload's captured length, in bytes. A
/// notification is a sentence or three; 64 KiB is orders of magnitude
/// beyond every real sender (mirroring `OSC52_CLIPBOARD_WRITE_CAP`'s
/// "comfortably covers any legitimate use" reasoning) while keeping the
/// hold-back buffer bounded no matter what the PTY streams.
const PAYLOAD_CAP: usize = 64 * 1024;

/// Which notification OSC is being captured — only matters at parse time.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CaptureKind {
    /// OSC 9: the whole payload is the body.
    Nine,
    /// OSC 777: `notify ; <title> ; <body>`, parsed at the terminator.
    SevenSeven7,
    /// OSC 7501: a program's report of its own state, or its question
    /// whether such reports are read (`core::program_status`). Not a
    /// notification, but taken off the stream the same way and for the
    /// same reason: the parser behind this scanner drops it unseen.
    ProgramStatus,
}

/// What one [`OscNotificationScanner::feed`] took out of a chunk.
#[derive(Debug, Default)]
pub(super) struct Scanned {
    /// The bytes for the VT parser: everything that is not one of this
    /// scanner's sequences, in order.
    pub bytes: Vec<u8>,
    /// The notifications completed by the chunk, in arrival order.
    pub notifications: Vec<TerminalNotification>,
    /// The OSC 7501 sequences completed by the chunk, in arrival order,
    /// each with where it stood in `bytes`: how many of them came before
    /// it. A question is answered there, after what the parser answers of
    /// the bytes before it and before what it answers of the bytes after.
    pub program_status: Vec<(usize, Message)>,
}

impl Scanned {
    /// Takes in a completed capture's payload.
    fn take(&mut self, kind: CaptureKind, payload: &[u8]) {
        match kind {
            CaptureKind::ProgramStatus => {
                let at = self.bytes.len();
                (self.program_status).extend(program_status::parse(payload).map(|m| (at, m)))
            }
            CaptureKind::Nine | CaptureKind::SevenSeven7 => {
                self.notifications.extend(parse_payload(kind, payload));
            }
        }
    }
}

/// Why [`OscNotificationScanner::scan_pass`] stopped.
enum PassOutcome {
    /// Nothing more classifiable in the buffer; consume through the offset
    /// and wait for the next chunk.
    NeedMore(usize),
    /// A notification OSC header was recognized; the capture is armed and
    /// the payload starts at the offset.
    Capture(usize),
}

/// Why [`OscNotificationScanner::scan_capture`] stopped.
enum CaptureOutcome {
    /// No terminator yet; consume through the offset and wait for the next
    /// chunk. While a capture is open the offset is always the payload
    /// start (undelivered payload bytes must not be consumed — they are
    /// only parsed once the terminator arrives), except once the capture
    /// is [`PAYLOAD_CAP`]-overflowing, where the payload is already emitted
    /// and disposable.
    NeedMore(usize),
    /// The sequence terminated; consume through the offset (past the
    /// terminator).
    Done(usize),
}

#[derive(Debug, Default)]
pub(super) struct OscNotificationScanner {
    /// Bytes held back from the previous [`Self::feed`] because they ended
    /// inside a not-yet-classifiable prefix (pass-through state) or inside
    /// a still-open capture. Everything before the resume point has been
    /// consumed and dispatched.
    buf: Vec<u8>,
    /// The capture currently in progress, if any.
    capture: Option<CaptureKind>,
    /// Offset in `buf` where the capture's payload starts (the byte after
    /// the `9 ;` / `777 ;` header). Only meaningful while `capture` is
    /// `Some` and the capture is not overflowing.
    payload_start: usize,
    /// Set once a capture has outgrown [`PAYLOAD_CAP`] with no terminator
    /// in sight: its (truncated) notification has been emitted and
    /// everything up to the terminator is now swallowed without buffering
    /// more than the trailing byte `ESC \` detection needs.
    overflowing: bool,
}

impl OscNotificationScanner {
    /// Feed one PTY chunk. Returns the bytes to hand to the VT parser (all
    /// the content this scanner does not take, in order) and what the
    /// sequences completed by this chunk said, in arrival order.
    pub(super) fn feed(&mut self, bytes: &[u8]) -> Scanned {
        self.buf.extend_from_slice(bytes);
        let mut found = Scanned::default();
        let mut pos = 0;
        loop {
            match self.capture {
                None => match self.scan_pass(pos, &mut found.bytes) {
                    PassOutcome::NeedMore(next) => {
                        pos = next;
                        break;
                    }
                    PassOutcome::Capture(next) => pos = next,
                },
                Some(kind) => match self.scan_capture(pos, kind, &mut found) {
                    CaptureOutcome::NeedMore(next) => {
                        pos = next;
                        break;
                    }
                    CaptureOutcome::Done(next) => {
                        pos = next;
                        self.capture = None;
                    }
                },
            }
        }
        // Drop the consumed prefix, rebasing the payload offset with it —
        // after this, a still-open capture's payload always starts at
        // offset 0, so the next feed rescans from there.
        if self.capture.is_some() {
            self.payload_start = self.payload_start.saturating_sub(pos);
        }
        self.buf.drain(..pos);
        // An overflowing capture is dead weight by definition (its
        // notification already went out truncated): keep only the trailing
        // byte, the one cross-chunk `ESC \` detection still needs.
        if self.overflowing && self.buf.len() > 1 {
            let tail = self.buf.split_off(self.buf.len() - 1);
            self.buf = tail;
        }
        found
    }

    /// What was fed and is neither with the parser nor taken as a
    /// sequence yet: the start of a sequence still coming in, introducer
    /// and all. Fed to a new scanner first, it goes on as this one would.
    /// (Of a capture past [`PAYLOAD_CAP`], whose notification already went
    /// out, only the introducer: the rest is swallowed either way.)
    pub(super) fn unread(&self) -> Vec<u8> {
        let Some(kind) = self.capture else {
            return self.buf.clone();
        };
        let mut bytes = match kind {
            CaptureKind::Nine => b"\x1b]9;".to_vec(),
            CaptureKind::SevenSeven7 => b"\x1b]777;".to_vec(),
            CaptureKind::ProgramStatus => b"\x1b]7501;".to_vec(),
        };
        if !self.overflowing {
            bytes.extend_from_slice(&self.buf[self.payload_start..]);
        }
        bytes
    }

    /// Pass-through scan from `pos`: copy every byte that is not part of a
    /// notification OSC to `out`, and either arm a capture when a
    /// notification header is recognized or hold back an incomplete
    /// prefix. Everything else — CSI sequences, other OSCs (title,
    /// clipboard, colors), stray ESCs — passes through byte-for-byte; the
    /// parser downstream owns it exactly as before this scanner existed.
    fn scan_pass(&mut self, mut pos: usize, out: &mut Vec<u8>) -> PassOutcome {
        loop {
            let buf = &self.buf;
            let Some(rel) = memchr(0x1b, &buf[pos..]) else {
                out.extend_from_slice(&buf[pos..]);
                return PassOutcome::NeedMore(buf.len());
            };
            let esc = pos + rel;
            out.extend_from_slice(&buf[pos..esc]);
            let Some(&after_esc) = buf.get(esc + 1) else {
                // The chunk ends mid-introducer; hold from the ESC. (Only
                // the ESC is held back — the next feed reclassifies.)
                return PassOutcome::NeedMore(esc);
            };
            if after_esc != b']' {
                // Not an OSC introducer. Pass the ESC through and rescan
                // from the byte after it — that byte may itself be an ESC
                // (`ESC ESC ] 9 ; …` chains), which must be classified on
                // its own, never swallowed as "some byte".
                out.push(0x1b);
                pos = esc + 1;
                continue;
            }
            // `ESC ]` — classify the OSC by its parameter number.
            let mut num: u32 = 0;
            let mut digits = 0;
            let mut i = esc + 2;
            while let Some(&b) = buf.get(i) {
                if !b.is_ascii_digit() {
                    break;
                }
                num = num.saturating_mul(10).saturating_add((b - b'0') as u32);
                digits += 1;
                i += 1;
            }
            let Some(&next) = buf.get(i) else {
                // The parameter number is still streaming in; hold from the
                // ESC — `ESC ] 7` must not be guessed to be OSC 7 before
                // its next byte arrives.
                return PassOutcome::NeedMore(esc);
            };
            let kind = match (digits, next) {
                (d, b';') if d > 0 && num == 9 => Some(CaptureKind::Nine),
                (d, b';') if d > 0 && num == 777 => Some(CaptureKind::SevenSeven7),
                (d, b';') if d > 0 && num == 7501 => Some(CaptureKind::ProgramStatus),
                _ => None,
            };
            match kind {
                Some(kind) => {
                    self.capture = Some(kind);
                    self.payload_start = i + 1;
                    self.overflowing = false;
                    return PassOutcome::Capture(i + 1);
                }
                None => {
                    // Any other OSC — title, palette, clipboard, or an
                    // empty/zero-parameter one — passes through whole
                    // (introducer through this byte) and stays the parser's
                    // business.
                    out.extend_from_slice(&buf[esc..=i]);
                    pos = i + 1;
                }
            }
        }
    }

    /// Capture scan from `pos` (which is `>= payload_start`): find the
    /// next BEL or ST, parse the payload accumulated since
    /// `payload_start`, and resume pass-through scanning after the
    /// terminator. A payload over [`PAYLOAD_CAP`] with no terminator in
    /// sight is emitted truncated once, then swallowed until a terminator
    /// eventually arrives.
    fn scan_capture(
        &mut self,
        pos: usize,
        kind: CaptureKind,
        found: &mut Scanned,
    ) -> CaptureOutcome {
        let start = self.payload_start;
        let mut pos = pos.max(start);
        loop {
            let buf = &self.buf;
            let stop = match (memchr(0x07, &buf[pos..]), memchr(0x1b, &buf[pos..])) {
                (Some(bell), Some(esc)) => pos + bell.min(esc),
                (Some(bell), None) => pos + bell,
                (None, Some(esc)) => pos + esc,
                (None, None) => {
                    if !self.overflowing && buf.len() - start > PAYLOAD_CAP {
                        // No terminator and already over the cap: emit the
                        // truncated notification now — there may never be a
                        // terminator — and swallow the rest until one shows
                        // up.
                        self.overflowing = true;
                        found.take(kind, &buf[start..start + PAYLOAD_CAP]);
                        return CaptureOutcome::NeedMore(buf.len());
                    }
                    if self.overflowing {
                        // Nothing left to preserve; keep scanning from the
                        // buffer end (the feed tail-trims to one byte).
                        return CaptureOutcome::NeedMore(buf.len());
                    }
                    // Retain from the payload start: everything scanned so
                    // far is undelivered payload — it is only parsed once
                    // the terminator arrives, never consumed as output.
                    return CaptureOutcome::NeedMore(start);
                }
            };
            if buf[stop] == 0x07 {
                if !self.overflowing {
                    found.take(kind, &buf[start..stop]);
                }
                return CaptureOutcome::Done(stop + 1);
            }
            // An ESC inside the capture: `ESC \` (ST) terminates; anything
            // else is payload content and the scan continues past it.
            match buf.get(stop + 1) {
                None => {
                    return CaptureOutcome::NeedMore(if self.overflowing {
                        buf.len()
                    } else {
                        start
                    });
                }
                Some(b'\\') => {
                    if !self.overflowing {
                        found.take(kind, &buf[start..stop]);
                    }
                    return CaptureOutcome::Done(stop + 2);
                }
                Some(_) => pos = stop + 2,
            }
        }
    }
}

/// Parse a completed capture payload into the wire type. Clamped at
/// [`PAYLOAD_CAP`] (the cap is the only defense against a hostile payload;
/// a legitimate notification never gets near it), lossy on UTF-8 (a
/// multibyte character may have been split across PTY chunks — better a
/// replacement character than a dropped notification), and trimmed at the
/// edges. Emits `None` for payloads that carry nothing to show.
fn parse_payload(kind: CaptureKind, payload: &[u8]) -> Option<TerminalNotification> {
    let payload = &payload[..payload.len().min(PAYLOAD_CAP)];
    let text = String::from_utf8_lossy(payload);
    let text = text.trim();
    match kind {
        // Not a notification: `Scanned::take` reads it elsewhere.
        CaptureKind::ProgramStatus => None,
        CaptureKind::Nine => {
            if text.is_empty() || is_conemu_progress(text) {
                return None;
            }
            Some(TerminalNotification {
                title: None,
                body: text.to_string(),
            })
        }
        CaptureKind::SevenSeven7 => {
            let mut parts = text.splitn(3, ';');
            let command = parts.next().unwrap_or("").trim();
            if !command.eq_ignore_ascii_case("notify") {
                return None;
            }
            let (title, body) = match (parts.next(), parts.next()) {
                (Some(title), Some(body)) => (Some(title.trim()), body.trim()),
                (Some(body), None) => (None, body.trim()),
                (None, _) => return None,
            };
            if title.is_none() && body.is_empty() {
                return None;
            }
            Some(TerminalNotification {
                title: title.filter(|t| !t.is_empty()).map(str::to_string),
                body: body.to_string(),
            })
        }
    }
}

/// Whether an OSC 9 payload is ConEmu's progress report: `4` alone or
/// `4;<state>[;<percent>]`. Matching the first `;`-separated token exactly
/// keeps a body like `42 tests passed` a notification.
fn is_conemu_progress(payload: &str) -> bool {
    payload.split(';').next() == Some("4")
}

/// First index of `needle` in `hay`, or `None`. A linear scan over the
/// bounded buffers here (payload ≤ [`PAYLOAD_CAP`], PTY chunks ≤ 64 KiB)
/// is plenty; no need for a substring-search dependency.
fn memchr(needle: u8, hay: &[u8]) -> Option<usize> {
    hay.iter().position(|&b| b == needle)
}

#[cfg(test)]
mod properties;

#[cfg(test)]
mod tests {
    use super::*;

    /// What a chunk leaves for the parser, and the notifications in it.
    fn feed(
        scanner: &mut OscNotificationScanner,
        bytes: &[u8],
    ) -> (Vec<u8>, Vec<TerminalNotification>) {
        let found = scanner.feed(bytes);
        (found.bytes, found.notifications)
    }

    fn feed_all(
        scanner: &mut OscNotificationScanner,
        chunks: &[&[u8]],
    ) -> (Vec<u8>, Vec<TerminalNotification>) {
        let mut passthrough = Vec::new();
        let mut notes = Vec::new();
        for chunk in chunks {
            let (out, batch) = feed(scanner, chunk);
            passthrough.extend(out);
            notes.extend(batch);
        }
        (passthrough, notes)
    }

    fn body_only(body: &str) -> TerminalNotification {
        TerminalNotification {
            title: None,
            body: body.to_string(),
        }
    }

    fn titled(title: &str, body: &str) -> TerminalNotification {
        TerminalNotification {
            title: Some(title.to_string()),
            body: body.to_string(),
        }
    }

    #[test]
    fn osc9_with_bel_terminator_is_extracted_and_removed() {
        let mut scanner = OscNotificationScanner::default();
        let (out, notes) = feed(&mut scanner, b"before\x1b]9;build done\x07after");
        assert_eq!(out, b"beforeafter");
        assert_eq!(notes, vec![body_only("build done")]);
    }

    #[test]
    fn osc9_with_st_terminator_is_extracted() {
        let mut scanner = OscNotificationScanner::default();
        let (out, notes) = feed(&mut scanner, b"\x1b]9;hello\x1b\\world");
        assert_eq!(out, b"world");
        assert_eq!(notes, vec![body_only("hello")]);
    }

    #[test]
    fn osc9_progress_report_is_swallowed_without_a_notification() {
        let mut scanner = OscNotificationScanner::default();
        let (out, notes) = feed(
            &mut scanner,
            b"a\x1b]9;4;1;80\x07b\x1b]9;4;0\x1b\\c\x1b]9;4\x07d",
        );
        assert_eq!(out, b"abcd");
        assert!(notes.is_empty());
    }

    #[test]
    fn osc9_body_starting_with_a_digit_four_is_still_a_notification() {
        let mut scanner = OscNotificationScanner::default();
        let (_, notes) = feed(&mut scanner, b"\x1b]9;42 tests passed\x07\x1b]9;4 done\x07");
        assert_eq!(
            notes,
            vec![body_only("42 tests passed"), body_only("4 done")]
        );
    }

    #[test]
    fn osc777_notify_with_title_and_body() {
        let mut scanner = OscNotificationScanner::default();
        let (out, notes) = feed(&mut scanner, b"\x1b]777;notify;Deploy;finished in 3s\x07!");
        assert_eq!(out, b"!");
        assert_eq!(notes, vec![titled("Deploy", "finished in 3s")]);
    }

    #[test]
    fn osc777_notify_body_only_has_no_title() {
        let mut scanner = OscNotificationScanner::default();
        let (_, notes) = feed(&mut scanner, b"\x1b]777;notify;just a body\x07");
        assert_eq!(notes, vec![body_only("just a body")]);
    }

    #[test]
    fn osc777_non_notify_is_swallowed_without_a_notification() {
        let mut scanner = OscNotificationScanner::default();
        let (out, notes) = feed(&mut scanner, b"a\x1b]777;other;stuff\x07b");
        assert_eq!(out, b"ab");
        assert!(notes.is_empty());
    }

    #[test]
    fn other_osc_codes_pass_through_untouched() {
        let mut scanner = OscNotificationScanner::default();
        let input = &b"a\x1b]0;my title\x07b\x1b]52;c;abc\x1b\\"[..];
        let (out, notes) = feed_all(&mut scanner, &[input]);
        assert_eq!(out, input);
        assert!(notes.is_empty());
    }

    #[test]
    fn csi_sequences_pass_through_untouched() {
        let mut scanner = OscNotificationScanner::default();
        let input = &b"\x1b[2J\x1b[31mred\x1b[0m"[..];
        let (out, notes) = feed_all(&mut scanner, &[input]);
        assert_eq!(out, input);
        assert!(notes.is_empty());
    }

    #[test]
    fn two_notifications_in_one_chunk() {
        let mut scanner = OscNotificationScanner::default();
        let (out, notes) = feed(
            &mut scanner,
            b"\x1b]9;one\x07mid\x1b]777;notify;T;B\x1b\\tail",
        );
        assert_eq!(out, b"midtail");
        assert_eq!(notes, vec![body_only("one"), titled("T", "B")]);
    }

    #[test]
    fn sequence_split_across_every_byte_offset_still_parses() {
        // Japanese test data is deliberate (AGENTS.md): the payload must
        // survive a chunk boundary landing inside a multibyte character.
        let seq: &[u8] = "\x1b]777;notify;Title;body with ; and 日本語\x07tail".as_bytes();
        for split in 0..seq.len() {
            let mut scanner = OscNotificationScanner::default();
            let (out, notes) = feed_all(&mut scanner, &[&seq[..split], &seq[split..]]);
            assert_eq!(
                notes,
                vec![titled("Title", "body with ; and 日本語")],
                "split at {split}"
            );
            assert_eq!(out, b"tail", "split at {split}");
        }
    }

    #[test]
    fn header_split_across_chunks_is_never_misclassified() {
        // `ESC ] 77` alone must not be taken for OSC 77 (or guessed to be
        // OSC 777), and `ESC ] 777 ;` completed by the second chunk must
        // be recognized as the notification header.
        let mut scanner = OscNotificationScanner::default();
        let (out, notes) = feed_all(&mut scanner, &[b"\x1b]77", b"7;notify;T;B\x07x"]);
        assert_eq!(out, b"x");
        assert_eq!(notes, vec![titled("T", "B")]);
    }

    #[test]
    fn empty_and_headerless_osc9_produce_nothing() {
        let mut scanner = OscNotificationScanner::default();
        // Empty body: dropped entirely (header still swallowed — the
        // parser would ignore OSC 9 anyway).
        let (out, notes) = feed(&mut scanner, b"\x1b]9;\x07x");
        assert_eq!(out, b"x");
        assert!(notes.is_empty());
        // No `;` at all: not a notification OSC — passed through byte-exact
        // for the parser to own.
        let input = &b"\x1b]9\x07"[..];
        let (out, notes) = feed_all(&mut scanner, &[input]);
        assert_eq!(out, input);
        assert!(notes.is_empty());
    }

    #[test]
    fn oversized_unterminated_payload_is_truncated_once_and_swallowed() {
        let mut scanner = OscNotificationScanner::default();
        let mut chunk = Vec::new();
        chunk.extend_from_slice(b"\x1b]9;");
        chunk.extend(std::iter::repeat_n(b'x', 100_000));
        // The flood stays bounded: after the over-cap chunk the scanner
        // keeps at most one byte (for cross-chunk `ESC \` detection), and
        // the truncated notification went out exactly once.
        let (_, notes) = feed(&mut scanner, &chunk);
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].body.len(), PAYLOAD_CAP);
        assert!(scanner.buf.len() <= 1);
        // The remainder is swallowed until the terminator; no second
        // emission, and the bytes after it pass through.
        let (out, notes) = feed_all(&mut scanner, &[b"more", b"\x07after"]);
        assert_eq!(out, b"after");
        assert!(notes.is_empty());
    }

    #[test]
    fn oversized_terminated_payload_is_truncated_once() {
        let mut scanner = OscNotificationScanner::default();
        let mut chunk = Vec::new();
        chunk.extend_from_slice(b"\x1b]9;");
        chunk.extend(std::iter::repeat_n(b'x', 100_000));
        chunk.extend_from_slice(b"\x07after");
        let (out, notes) = feed(&mut scanner, &chunk);
        assert_eq!(out, b"after");
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].body.len(), PAYLOAD_CAP);
    }

    #[test]
    fn bare_esc_inside_payload_stays_payload() {
        // A malformed ESC not followed by `\` is payload content: the scan
        // keeps looking for BEL/ST instead of resyncing mid-notification.
        let mut scanner = OscNotificationScanner::default();
        let (out, notes) = feed(&mut scanner, b"\x1b]9;weird\x1b[31mbody\x07x");
        assert_eq!(out, b"x");
        assert_eq!(notes, vec![body_only("weird\x1b[31mbody")]);
    }

    #[test]
    fn a_program_status_report_comes_off_the_stream_whole() {
        let mut scanner = OscNotificationScanner::default();
        let found = scanner.feed(b"a\x1b]7501;state=working:app=x\x1b\\b\x1b]7501;?\x07c");
        assert_eq!(found.bytes, b"abc");
        assert!(found.notifications.is_empty());
        assert_eq!(found.program_status.len(), 2);
        assert_eq!(found.program_status[0].0, 1);
        assert_eq!(found.program_status[1], (2, Message::Query));
    }

    #[test]
    fn what_is_unread_goes_on_in_another_scanner_as_in_this_one() {
        let whole =
            b"a\x1b]9;one\x07b\x1b]777;notify;t;two\x1b\\c\x1b]7501;state=done\x07d\x1b]2;x\x07e";
        let mut alone = OscNotificationScanner::default();
        let all = alone.feed(whole);
        for cut in 0..=whole.len() {
            let mut first = OscNotificationScanner::default();
            let before = first.feed(&whole[..cut]);
            let mut second = OscNotificationScanner::default();
            let mut rest = first.unread();
            rest.extend_from_slice(&whole[cut..]);
            let after = second.feed(&rest);
            let bytes = [before.bytes, after.bytes].concat();
            assert_eq!(bytes, all.bytes, "cut at {cut}");
            assert_eq!(
                [before.notifications, after.notifications].concat(),
                all.notifications,
                "cut at {cut}"
            );
            assert_eq!(
                before.program_status.len() + after.program_status.len(),
                all.program_status.len(),
                "cut at {cut}"
            );
        }
    }

    #[test]
    fn a_program_status_report_split_across_chunks_is_read_once() {
        let mut scanner = OscNotificationScanner::default();
        let whole = b"\x1b]7501;state=blocked:kind=question\x1b\\";
        for cut in 1..whole.len() {
            let mut scanner_at = OscNotificationScanner::default();
            let first = scanner_at.feed(&whole[..cut]);
            let second = scanner_at.feed(&whole[cut..]);
            assert!(
                first.bytes.is_empty() && second.bytes.is_empty(),
                "cut at {cut}"
            );
            assert_eq!(first.program_status.len() + second.program_status.len(), 1);
        }
        // OSC 7 and OSC 750 are other sequences, and stay the parser's.
        let found = scanner.feed(b"\x1b]7;file:///tmp\x07\x1b]750;x\x07");
        assert_eq!(found.bytes, b"\x1b]7;file:///tmp\x07\x1b]750;x\x07");
        assert!(found.program_status.is_empty());
    }
}
