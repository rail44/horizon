//! The scanner's contract over generated streams: what cutting a stream
//! into chunks may not change, and what a stream built from known pieces
//! gives. Each is written once and checked with proptest and with ephyra
//! over the same shapes of input.

use super::OscNotificationScanner;
use crate::contract::TerminalNotification;
use crate::core::program_status::Message;

/// What feeding a stream gives: the bytes for the parser, the
/// notifications, the program-status messages with where each stood in
/// those bytes, and what the scanner still holds unread at the end.
#[derive(Debug, Default, PartialEq)]
struct Fed {
    bytes: Vec<u8>,
    notifications: Vec<TerminalNotification>,
    program_status: Vec<(usize, Message)>,
    unread: Vec<u8>,
}

/// Feeds `stream` to one scanner in the chunks `cuts` (offsets, in any
/// order, clamped to the stream) make of it.
fn feed(stream: &[u8], cuts: &[usize]) -> Fed {
    let mut cuts: Vec<usize> = cuts.iter().map(|&cut| cut.min(stream.len())).collect();
    cuts.sort_unstable();
    let mut scanner = OscNotificationScanner::default();
    let mut fed = Fed::default();
    let mut from = 0;
    for to in cuts.into_iter().chain([stream.len()]) {
        let found = scanner.feed(&stream[from..to]);
        let at = fed.bytes.len();
        (fed.program_status).extend(found.program_status.into_iter().map(|(i, m)| (at + i, m)));
        fed.bytes.extend(found.bytes);
        fed.notifications.extend(found.notifications);
        from = to;
    }
    fed.unread = scanner.unread();
    fed
}

/// Where a stream is cut into chunks changes nothing the scanner gives.
fn cutting_changes_nothing(stream: &[u8], cuts: &[usize]) -> Result<(), String> {
    let whole = feed(stream, &[]);
    let cut = feed(stream, cuts);
    if whole == cut {
        Ok(())
    } else {
        Err(format!(
            "{stream:?} cut at {cuts:?}: {cut:?}, whole: {whole:?}"
        ))
    }
}

/// A part of a stream whose effect is known.
#[derive(Clone, Debug, PartialEq, ephyra::Arbitrary)]
enum Piece {
    /// Bytes with no ESC in them: the parser's.
    Text {
        #[ephyra(gen = ephyra::gens::vec(ephyra::gens::pick_from(TEXT.to_vec())).len(0..=6))]
        bytes: Vec<u8>,
    },
    /// A CSI sequence: the parser's.
    Csi {
        #[ephyra(gen = ephyra::gens::int(0u8..=99))]
        parameter: u8,
        #[ephyra(gen = ephyra::gens::pick_from(b"mHJK".to_vec()))]
        last: u8,
    },
    /// A window title, OSC 0: the parser's.
    Title {
        #[ephyra(gen = word(0))]
        title: String,
    },
    /// OSC 9: a notification of its body.
    Nine {
        #[ephyra(gen = word(1))]
        body: String,
        st: bool,
    },
    /// OSC 777 `notify`: a notification of its title and body.
    Notify {
        #[ephyra(gen = ephyra::gens::option(word(1)))]
        title: Option<String>,
        #[ephyra(gen = word(1))]
        body: String,
        st: bool,
    },
    /// ConEmu's progress report in OSC 9: taken off, no notification.
    Progress {
        #[ephyra(gen = ephyra::gens::int(0u8..=4))]
        state: u8,
        #[ephyra(gen = ephyra::gens::int(0u8..=100))]
        percent: u8,
    },
}

/// Whether `piece` is one whose effect [`Piece::parts`] knows: text with
/// no ESC, and titles and bodies of letters, a body never empty.
#[ephyra::generator]
fn is_known_piece(piece: &Piece) -> bool {
    let letters = |text: &str| text.chars().all(|c| c.is_ascii_lowercase());
    match piece {
        Piece::Text { bytes } => !bytes.contains(&0x1b),
        Piece::Csi { parameter, last } => *parameter <= 99 && b"mHJK".contains(last),
        Piece::Title { title } => letters(title),
        Piece::Nine { body, .. } => !body.is_empty() && letters(body),
        Piece::Notify { title, body, .. } => {
            title.as_deref().is_none_or(|t| !t.is_empty() && letters(t))
                && !body.is_empty()
                && letters(body)
        }
        Piece::Progress { state, percent } => *state <= 4 && *percent <= 100,
    }
}

/// The pieces the properties below are made of.
#[ephyra::generator(is_known_piece)]
fn known_pieces() -> ephyra::BoxGen<Piece> {
    use ephyra::{Arbitrary, GenExt};
    Piece::arbitrary().boxed()
}

/// Bytes text is made of: none is ESC, but some are what the sequences
/// are made of.
const TEXT: &[u8] = b"a9;7]\\\x07 ";

/// Letters, at least `least` of them: what a title or a body here is.
fn word(least: usize) -> impl ephyra::Gen<Value = String> {
    let letters = ephyra::gens::pick_from(('a'..='z').collect());
    ephyra::gens::string_len(letters, least..=6)
}

impl Piece {
    /// The piece as bytes in a stream; what of them the parser gets; the
    /// notification it is.
    fn parts(&self) -> (Vec<u8>, Vec<u8>, Option<TerminalNotification>) {
        let end = |st: bool| if st { "\x1b\\" } else { "\x07" };
        match self {
            Self::Text { bytes } => (bytes.clone(), bytes.clone(), None),
            Self::Csi { parameter, last } => {
                let bytes = [format!("\x1b[{parameter}").as_bytes(), &[*last]].concat();
                (bytes.clone(), bytes, None)
            }
            Self::Title { title } => {
                let bytes = format!("\x1b]0;{title}\x07").into_bytes();
                (bytes.clone(), bytes, None)
            }
            Self::Nine { body, st } => {
                let bytes = format!("\x1b]9;{body}{}", end(*st)).into_bytes();
                let note = TerminalNotification {
                    title: None,
                    body: body.clone(),
                };
                (bytes, Vec::new(), Some(note))
            }
            Self::Notify { title, body, st } => {
                let header = title.as_ref().map_or(String::new(), |t| format!("{t};"));
                let bytes = format!("\x1b]777;notify;{header}{body}{}", end(*st)).into_bytes();
                let note = TerminalNotification {
                    title: title.clone(),
                    body: body.clone(),
                };
                (bytes, Vec::new(), Some(note))
            }
            Self::Progress { state, percent } => {
                let bytes = format!("\x1b]9;4;{state};{percent}\x07").into_bytes();
                (bytes, Vec::new(), None)
            }
        }
    }
}

/// A stream made of `pieces`, cut at `cuts`, gives the parser the bytes of
/// the pieces that are the parser's and the notifications of the others,
/// in order, and leaves nothing unread.
fn pieces_give_what_they_are(pieces: &[Piece], cuts: &[usize]) -> Result<(), String> {
    let mut stream = Vec::new();
    let mut expected = Fed::default();
    for piece in pieces {
        let (bytes, parsed, note) = piece.parts();
        stream.extend(bytes);
        expected.bytes.extend(parsed);
        expected.notifications.extend(note);
    }
    let fed = feed(&stream, cuts);
    if fed == expected {
        Ok(())
    } else {
        Err(format!(
            "{pieces:?} cut at {cuts:?}: {fed:?}, expected {expected:?}"
        ))
    }
}

/// Bytes a raw stream is drawn from when it is not any byte at all: what
/// the sequences are made of, and a letter.
const ALPHABET: &[u8] = b"\x1b]9;74501\x07\\a";

/// How long a raw stream gets, and how many cuts a stream gets.
const STREAM: usize = 64;
const CUTS: usize = 3;

mod with_proptest {
    use super::*;
    use proptest::prelude::*;

    fn word(least: usize) -> impl Strategy<Value = String> {
        proptest::collection::vec(proptest::char::range('a', 'z'), least..=6)
            .prop_map(|letters| letters.into_iter().collect())
    }

    fn piece() -> impl Strategy<Value = Piece> {
        let text = proptest::collection::vec(proptest::sample::select(TEXT.to_vec()), 0..=6);
        prop_oneof![
            text.prop_map(|bytes| Piece::Text { bytes }),
            (0u8..=99, proptest::sample::select(b"mHJK".to_vec()))
                .prop_map(|(parameter, last)| Piece::Csi { parameter, last }),
            word(0).prop_map(|title| Piece::Title { title }),
            (word(1), any::<bool>()).prop_map(|(body, st)| Piece::Nine { body, st }),
            (proptest::option::of(word(1)), word(1), any::<bool>())
                .prop_map(|(title, body, st)| Piece::Notify { title, body, st }),
            (0u8..=4, 0u8..=100).prop_map(|(state, percent)| Piece::Progress { state, percent }),
        ]
    }

    fn cuts() -> impl Strategy<Value = Vec<usize>> {
        proptest::collection::vec(0..=STREAM * 2, 0..=CUTS)
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(10_000))]

        #[test]
        fn pieces((pieces, cuts) in (proptest::collection::vec(piece(), 0..=8), cuts())) {
            if let Err(why) = pieces_give_what_they_are(&pieces, &cuts) {
                prop_assert!(false, "{}", why);
            }
        }

        #[test]
        fn any_bytes((stream, cuts) in (proptest::collection::vec(any::<u8>(), 0..=STREAM), cuts())) {
            if let Err(why) = cutting_changes_nothing(&stream, &cuts) {
                prop_assert!(false, "{}", why);
            }
        }

        #[test]
        fn alphabet_bytes((stream, cuts) in (
            proptest::collection::vec(proptest::sample::select(ALPHABET.to_vec()), 0..=STREAM),
            cuts(),
        )) {
            if let Err(why) = cutting_changes_nothing(&stream, &cuts) {
                prop_assert!(false, "{}", why);
            }
        }
    }
}

mod with_ephyra {
    use super::*;
    use ephyra::gens;
    use ephyra::{Arbitrary, Gen};

    fn cuts() -> impl Gen<Value = Vec<usize>> {
        gens::vec(gens::int(0..=STREAM * 2)).len(0..=CUTS)
    }

    fn any_bytes() -> impl Gen<Value = (Vec<u8>, Vec<usize>)> {
        (gens::vec(gens::int(0u8..=255)).len(0..=STREAM), cuts())
    }

    #[ephyra::test(gen = (gens::vec(Piece::arbitrary()).len(0..=8), cuts()), tests = 10_000)]
    fn pieces(input: (Vec<Piece>, Vec<usize>)) -> Result<(), String> {
        pieces_give_what_they_are(&input.0, &input.1)
    }

    #[ephyra::test(gen = any_bytes(), tests = 10_000)]
    fn any_bytes_random(input: (Vec<u8>, Vec<usize>)) -> Result<(), String> {
        cutting_changes_nothing(&input.0, &input.1)
    }

    #[ephyra::test(
        gen = any_bytes(),
        tests = 10_000,
        search = |run| {
            let mut pool = ephyra::loops::Fifo::new();
            ephyra::loops::fuzz(run, &mut pool, 10_000);
        }
    )]
    fn any_bytes_fuzzed(input: (Vec<u8>, Vec<usize>)) -> Result<(), String> {
        cutting_changes_nothing(&input.0, &input.1)
    }

    #[ephyra::test(
        gen = (gens::vec(gens::pick_from(ALPHABET.to_vec())).len(0..=STREAM), cuts()),
        tests = 10_000
    )]
    fn alphabet_bytes(input: (Vec<u8>, Vec<usize>)) -> Result<(), String> {
        cutting_changes_nothing(&input.0, &input.1)
    }
}
