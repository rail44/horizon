//! The shapes of the characters drawn as geometry, over generated cells:
//! cells anywhere, of any size, at a fractional place. The shell gives
//! cells in device pixels and a scale of one, as here.

use ephyra::{Arbitrary, gens};

use super::*;

/// Every character the module draws, in its ranges and around them.
fn candidates() -> impl Iterator<Item = char> {
    let around = [
        0x2400..0x2A00,
        BRAILLE_PATTERNS_START..BRAILLE_PATTERNS_END + 0x10,
        SEXTANT_MOSAIC_START - 0x10..SEXTANT_MOSAIC_END + 0x10,
    ];
    around
        .into_iter()
        .flatten()
        .chain(['a' as u32, ' ' as u32, '█' as u32 - 1])
        .filter_map(char::from_u32)
}

/// The shapes `glyph_shapes` gives, and whether it said it drew `ch`.
fn shapes(cell: Bounds<Pixels>, ch: char, font_size: f32) -> (bool, Vec<GlyphShape>) {
    let mut drawn = Vec::new();
    let covered = glyph_shapes(cell, ch, font_size, &mut |shape| drawn.push(shape));
    (covered, drawn)
}

fn cell(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
    Bounds {
        origin: Point { x, y },
        size: Size { width, height },
    }
}

/// A character is drawn as geometry exactly where `is_geometric` says it
/// is; where it is not, nothing is drawn.
#[test]
fn a_character_is_drawn_as_geometry_exactly_where_it_is_said_to_be() {
    let place = cell(10.0, 20.0, 9.0, 18.0);
    for ch in candidates() {
        let (covered, drawn) = shapes(place, ch, 13.0);
        assert_eq!(covered, is_geometric(ch), "{ch:?} U+{:04X}", ch as u32);
        if !covered {
            assert!(drawn.is_empty(), "{ch:?} drew {drawn:?}");
        }
    }
}

/// A cell: where, how big for its font (a terminal's cell is about half
/// as wide as its font is big, and a little taller), the font's size, and
/// which drawn character, counted round.
#[derive(Clone, Debug, PartialEq, ephyra::Arbitrary)]
struct Placed {
    #[ephyra(gen = gens::int(0u16..=4000))]
    x: u16,
    #[ephyra(gen = gens::int(0u16..=4000))]
    y: u16,
    /// Hundredths of the font's size.
    #[ephyra(gen = gens::int(50u16..=70))]
    width: u16,
    #[ephyra(gen = gens::int(110u16..=160))]
    height: u16,
    #[ephyra(gen = gens::int(8u8..=32))]
    font_size: u8,
    #[ephyra(gen = gens::int(0u16..=u16::MAX))]
    pick: u16,
}

impl Placed {
    /// The cell, placed in quarters of a pixel.
    fn cell(&self) -> Bounds<Pixels> {
        let font = f32::from(self.font_size);
        cell(
            f32::from(self.x) / 4.0,
            f32::from(self.y) / 4.0,
            font * f32::from(self.width) / 100.0,
            font * f32::from(self.height) / 100.0,
        )
    }
}

fn drawn_characters() -> Vec<char> {
    candidates().filter(|ch| is_geometric(*ch)).collect()
}

/// A filled part of a character is whole pixels, inside its cell as the
/// cell is laid on whole pixels.
#[ephyra::test(gen = Placed::arbitrary(), tests = 5_000)]
fn a_fill_is_whole_pixels_inside_its_cell(placed: Placed) -> Result<(), String> {
    let characters = drawn_characters();
    let ch = characters[usize::from(placed.pick) % characters.len()];
    let place = placed.cell();
    let (left, top) = (place.origin.x.round(), place.origin.y.round());
    let right = (place.origin.x + place.size.width).round();
    let bottom = (place.origin.y + place.size.height).round();
    let (_, drawn) = shapes(place, ch, f32::from(placed.font_size));
    for shape in drawn {
        let GlyphShape::Fill { bounds, alpha } = shape else {
            continue;
        };
        let edges = [
            bounds.origin.x,
            bounds.origin.y,
            bounds.origin.x + bounds.size.width,
            bounds.origin.y + bounds.size.height,
        ];
        if edges.iter().any(|edge| edge.fract() != 0.0) {
            return Err(format!("{ch:?}: {bounds:?} off whole pixels"));
        }
        let inside = edges[0] >= left && edges[1] >= top && edges[2] <= right && edges[3] <= bottom;
        if !inside || bounds.size.width <= 0.0 || bounds.size.height <= 0.0 {
            return Err(format!(
                "{ch:?}: {bounds:?} not inside {:?}",
                (left, top, right, bottom)
            ));
        }
        if !(alpha > 0.0 && alpha <= 1.0) {
            return Err(format!("{ch:?}: alpha {alpha}"));
        }
    }
    Ok(())
}

/// The spans along the edge at `at` (`x` for a vertical edge, `y` for a
/// horizontal one) that `drawn` fills up to it from one side.
fn spans_at(drawn: &[GlyphShape], at: f32, vertical: bool, from_before: bool) -> Vec<(f32, f32)> {
    let mut spans: Vec<(f32, f32)> = (drawn.iter())
        .filter_map(|shape| match shape {
            GlyphShape::Fill { bounds, .. } => Some(*bounds),
            _ => None,
        })
        .filter(|bounds| {
            let (start, end) = match vertical {
                true => (bounds.origin.x, bounds.origin.x + bounds.size.width),
                false => (bounds.origin.y, bounds.origin.y + bounds.size.height),
            };
            if from_before { end == at } else { start == at }
        })
        .map(|bounds| match vertical {
            true => (bounds.origin.y, bounds.origin.y + bounds.size.height),
            false => (bounds.origin.x, bounds.origin.x + bounds.size.width),
        })
        .collect();
    spans.sort_by(|a, b| a.partial_cmp(b).unwrap());
    spans
}

/// Whether every span of `inner` lies within the union of `outer`.
fn covered(inner: &[(f32, f32)], outer: &[(f32, f32)]) -> bool {
    let mut merged: Vec<(f32, f32)> = Vec::new();
    for &(start, end) in outer {
        match merged.last_mut() {
            Some(last) if start <= last.1 => last.1 = last.1.max(end),
            _ => merged.push((start, end)),
        }
    }
    (inner.iter()).all(|(start, end)| (merged.iter()).any(|(from, to)| from <= start && end <= to))
}

/// The plain line of `style`, across (`─ ━ ═`) or down (`│ ┃ ║`).
fn plain(style: BoxLineStyle, across: bool) -> char {
    match (style, across) {
        (BoxLineStyle::Heavy, true) => '━',
        (BoxLineStyle::Double, true) => '═',
        (_, true) => '─',
        (BoxLineStyle::Heavy, false) => '┃',
        (BoxLineStyle::Double, false) => '║',
        (_, false) => '│',
    }
}

/// Two line characters side by side, the first's arm to the right the
/// second's to the left in the same style, both reach the cells' edge
/// where a plain line of that style does, and plain lines meet there
/// themselves; so for two one above the other. A box drawn of them has no
/// seam. (A stroke along the edge, not across it, may touch it too.)
#[ephyra::test(gen = (Placed::arbitrary(), gens::int(0u16..=1000), gens::pick_from(vec![false, true])), tests = 5_000)]
fn lines_meet_across_a_cells_edge_without_a_seam(input: (Placed, u16, bool)) -> Result<(), String> {
    let (placed, other, across) = input;
    let lines: Vec<(char, BoxDrawSegments)> = (0x2500..=0x257F)
        .filter_map(char::from_u32)
        .filter_map(|ch| box_draw_segments(ch).map(|segments| (ch, segments)))
        .collect();
    let (first, first_segments) = lines[usize::from(placed.pick) % lines.len()];
    let arm = |segments: &BoxDrawSegments| match across {
        true => (segments.right, segments.left),
        false => (segments.down, segments.up),
    };
    let (out, _) = arm(&first_segments);
    if out == BoxLineStyle::None {
        return Ok(());
    }
    let partners: Vec<char> = (lines.iter())
        .filter(|(_, segments)| arm(segments).1 == out)
        .map(|(ch, _)| *ch)
        .collect();
    let second = partners[usize::from(other) % partners.len()];
    let place = placed.cell();
    let next = match across {
        true => cell(
            place.origin.x + place.size.width,
            place.origin.y,
            place.size.width,
            place.size.height,
        ),
        false => cell(
            place.origin.x,
            place.origin.y + place.size.height,
            place.size.width,
            place.size.height,
        ),
    };
    let font_size = f32::from(placed.font_size);
    let at = |where_: Bounds<Pixels>, ch: char| shapes(where_, ch, font_size).1;
    let edge = match across {
        true => (place.origin.x + place.size.width).round(),
        false => (place.origin.y + place.size.height).round(),
    };
    let line = plain(out, across);
    let ending = spans_at(&at(place, first), edge, across, true);
    let starting = spans_at(&at(next, second), edge, across, false);
    let plain_ending = spans_at(&at(place, line), edge, across, true);
    let plain_starting = spans_at(&at(next, line), edge, across, false);
    let failure = |what: &str| {
        Err(format!(
            "{what}: {first:?} {ending:?} then {second:?} {starting:?} at {edge}, \
             a plain {line:?} {plain_ending:?} then {plain_starting:?}"
        ))
    };
    // A double line is two strokes across the edge, the others one.
    let strokes = if out == BoxLineStyle::Double { 2 } else { 1 };
    if plain_ending.len() != strokes || plain_ending != plain_starting {
        return failure("plain lines do not meet");
    }
    if !covered(&plain_ending, &ending) {
        return failure("the first stops short of the edge");
    }
    if !covered(&plain_starting, &starting) {
        return failure("the second starts short of the edge");
    }
    Ok(())
}

/// The sixths of a cell a sextant fills, as bits (bit `row * 2 + col`).
fn sixths(ch: char) -> u8 {
    let (width, height) = (60.0, 90.0);
    let (_, drawn) = shapes(cell(0.0, 0.0, width, height), ch, 13.0);
    let mut bits = 0;
    for shape in drawn {
        let GlyphShape::Fill { bounds, .. } = shape else {
            continue;
        };
        for row in 0..3 {
            for col in 0..2 {
                let (x, y) = (col as f32 * width / 2.0, row as f32 * height / 3.0);
                let filled = bounds.origin.x <= x
                    && x + width / 2.0 <= bounds.origin.x + bounds.size.width
                    && bounds.origin.y <= y
                    && y + height / 3.0 <= bounds.origin.y + bounds.size.height;
                if filled {
                    bits |= 1 << (row * 2 + col);
                }
            }
        }
    }
    bits
}

/// The 60 sextants are each of the patterns of a cell's six sixths but
/// none, all, the left half and the right half (which are space, █, ▌ and
/// ▐), once, in their order.
#[test]
fn the_sextants_are_every_pattern_but_four_once_in_order() {
    let left = 0b01_0101;
    let right = 0b10_1010;
    let expected: Vec<u8> = (1..63)
        .filter(|bits| *bits != left && *bits != right)
        .collect();
    let drawn: Vec<u8> = (SEXTANT_MOSAIC_START..=SEXTANT_MOSAIC_END)
        .filter_map(char::from_u32)
        .map(sixths)
        .collect();
    assert_eq!(drawn, expected);
}

/// A line is as thick as its stroke wherever its cell is placed: a light
/// line's stroke, and a heavy line's twice that, in whole pixels.
#[ephyra::test(gen = Placed::arbitrary(), tests = 5_000)]
fn a_line_is_as_thick_as_its_stroke_wherever_its_cell_is(placed: Placed) -> Result<(), String> {
    let place = placed.cell();
    let font_size = f32::from(placed.font_size);
    let light = (font_size * 0.0675).ceil().max(1.0);
    for (line, stroke, across) in [
        ('─', light, false),
        ('│', light, true),
        ('━', light * 2.0, false),
        ('┃', light * 2.0, true),
    ] {
        let (_, drawn) = shapes(place, line, font_size);
        let [GlyphShape::Fill { bounds, .. }] = drawn[..] else {
            return Err(format!("{line:?} drew {drawn:?}"));
        };
        let thickness = if across {
            bounds.size.width
        } else {
            bounds.size.height
        };
        if thickness != stroke {
            return Err(format!(
                "{line:?} is {thickness} thick, its stroke {stroke}"
            ));
        }
    }
    Ok(())
}

/// A rounded corner's line leaves the cell where a light line across that
/// edge does, as wide: it joins the light lines beside it.
#[ephyra::test(gen = Placed::arbitrary(), tests = 5_000)]
fn a_rounded_corner_joins_the_light_lines_beside_it(placed: Placed) -> Result<(), String> {
    let place = placed.cell();
    let font_size = f32::from(placed.font_size);
    let (left, top) = (place.origin.x.round(), place.origin.y.round());
    let right = (place.origin.x + place.size.width).round();
    let bottom = (place.origin.y + place.size.height).round();
    for corner in ['╭', '╮', '╯', '╰'] {
        let (_, drawn) = shapes(place, corner, font_size);
        let [GlyphShape::RoundedCorner(path)] = drawn[..] else {
            return Err(format!("{corner:?} drew {drawn:?}"));
        };
        for end in [path.start, path.end] {
            let half = path.stroke_width / 2.0;
            // Which edge it leaves by, and the light line across it.
            let (span, line, edge, vertical, from_before) = if end.x == left || end.x == right {
                (
                    (end.y - half, end.y + half),
                    '─',
                    end.x,
                    true,
                    end.x == right,
                )
            } else if end.y == top || end.y == bottom {
                (
                    (end.x - half, end.x + half),
                    '│',
                    end.y,
                    false,
                    end.y == bottom,
                )
            } else {
                return Err(format!(
                    "{corner:?} ends at {end:?}, on no edge of the cell"
                ));
            };
            let (_, light) = shapes(place, line, font_size);
            let spans = spans_at(&light, edge, vertical, from_before);
            if spans != [span] {
                return Err(format!(
                    "{corner:?} leaves {edge} at {span:?}, a light line at {spans:?}"
                ));
            }
        }
    }
    Ok(())
}
