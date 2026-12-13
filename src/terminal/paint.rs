//! The terminal's frame painted: a row shaped once and drawn again only
//! when it differs from the one drawn before, every glyph at its cell's
//! place rather than where the font's own advances would put it, and the
//! rows kept as pixels on the renderer's device
//! (`docs/terminal-row-texture-design.md`).

use std::cell::Cell;
use std::rc::Rc;

use anyrender::{AntiAliasing, PaintScene};
use horizon_shell_runtime::terminal_glyphs::{self as drawn_glyphs, GlyphShape};
use horizon_terminal_core::{
    NamedColor, TerminalColor, TerminalCursorShape, TerminalLine, TerminalSelection, TerminalStyle,
    TerminalUnderline, fixed_palette_rgb,
};
use horizon_theme_css::TerminalLook;
use kurbo::{Affine, Rect, Stroke};
use parley::{Layout, PositionedLayoutItem};
use peniko::{Color, Fill};

use super::State;
use super::rows::{row_height, row_px, scroll_shift};
use super::shaping::{Ink, Row, Shaper};
use super::slots;
use super::store::{Ground, RowStore, Wanted};

fn dim(color: [u8; 3], toward: [u8; 3]) -> [u8; 3] {
    std::array::from_fn(|channel| ((color[channel] as u16 + toward[channel] as u16) / 2) as u8)
}

/// The colors a frame's logical ones are: the theme's, and over them the
/// ones the program in the terminal has set (OSC 4, 10, 11, 12), by their
/// place in the palette.
#[derive(Clone, Copy)]
struct Palette<'a> {
    look: &'a TerminalLook,
    set: &'a [(u16, [u8; 3])],
}

impl Palette<'_> {
    fn rgb(&self, color: TerminalColor) -> [u8; 3] {
        let place = match color {
            TerminalColor::Rgb(_) => None,
            TerminalColor::Indexed(index) => Some(index as u16),
            TerminalColor::Named(named) => named.override_index(),
        };
        let set = place.and_then(|place| {
            let at = (self.set).binary_search_by_key(&place, |(place, _)| *place);
            Some(self.set[at.ok()?].1)
        });
        set.unwrap_or_else(|| rgb(color, self.look))
    }

    fn background(&self) -> [u8; 3] {
        self.rgb(TerminalColor::Named(NamedColor::Background))
    }

    fn cursor(&self) -> [u8; 3] {
        self.rgb(TerminalColor::Named(NamedColor::Cursor))
    }
}

/// A frame's logical color in the theme's.
fn rgb(color: TerminalColor, look: &TerminalLook) -> [u8; 3] {
    use NamedColor::*;
    let dim = |color| dim(color, look.background);
    match color {
        TerminalColor::Rgb(rgb) => rgb,
        TerminalColor::Indexed(index) if index < 16 => look.ansi[index as usize],
        TerminalColor::Indexed(index) => fixed_palette_rgb(index).unwrap_or(look.foreground),
        TerminalColor::Named(named) => match named {
            Foreground | BrightForeground => look.foreground,
            DimForeground => dim(look.foreground),
            Background => look.background,
            Cursor => look.cursor,
            Black | Red | Green | Yellow | Blue | Magenta | Cyan | White | BrightBlack
            | BrightRed | BrightGreen | BrightYellow | BrightBlue | BrightMagenta | BrightCyan
            | BrightWhite => look.ansi[named.override_index().unwrap_or(0) as usize],
            DimBlack => dim(look.ansi[0]),
            DimRed => dim(look.ansi[1]),
            DimGreen => dim(look.ansi[2]),
            DimYellow => dim(look.ansi[3]),
            DimBlue => dim(look.ansi[4]),
            DimMagenta => dim(look.ansi[5]),
            DimCyan => dim(look.ansi[6]),
            DimWhite => dim(look.ansi[7]),
        },
    }
}

/// One row as drawn: the line it was shaped from, and for each character
/// the column it starts at.
pub(super) struct Shaped {
    pub(super) line: TerminalLine,
    row: Row,
    layout: Layout<Ink>,
    /// The characters drawn from shapes and not from a font (box drawing,
    /// block elements, sextants, Braille): each one's column and color. A
    /// font's glyph cannot fill a cell taller than its em box, and its
    /// edges leave seams between cells.
    drawn: Vec<(usize, char, [u8; 3])>,
    /// The lines under and through runs of cells.
    lines: Vec<Ruled>,
    /// The hash of `line` a row store finds the row by
    /// (`slots::hash_of`), taken once, when the row is shaped.
    pub(super) hash: u64,
    /// Whether the row draws nothing but the ground: no background of its
    /// own, no ink, no shapes, no lines.
    pub(super) blank: bool,
    /// Which shaping this is, of all on this thread: a row store that holds
    /// the row it was shaped from knows it again without comparing lines.
    pub(super) shaping: u64,
}

thread_local! {
    static SHAPINGS: Cell<u64> = const { Cell::new(0) };
}

/// A run of cells with a line under it, through it, or both.
struct Ruled {
    columns: std::ops::Range<usize>,
    under: Option<(TerminalUnderline, [u8; 3])>,
    through: Option<[u8; 3]>,
}

fn shape(line: &TerminalLine, shaper: &mut Shaper, scale: f32, palette: Palette) -> Shaped {
    let (mut colors, mut italics, mut backgrounds) = (Vec::new(), Vec::new(), Vec::new());
    let mut lines = Vec::new();
    for run in &line.runs {
        let style = &run.style;
        let ink = palette.rgb(style.fg);
        if !run.bytes.is_empty() {
            colors.push((run.bytes.clone(), Ink(ink)));
            if style.italic {
                italics.push(run.bytes.clone());
            }
        }
        let background = palette.rgb(style.bg);
        if background != palette.background() {
            backgrounds.push((run.columns.clone(), background));
        }
        // A link is underlined, whatever it was written with, unless it
        // was written with an underline of its own.
        let under = match (style.underline, &style.url) {
            (TerminalUnderline::None, None) => None,
            (TerminalUnderline::None, Some(_)) => Some(TerminalUnderline::Single),
            (kind, _) => Some(kind),
        };
        let under = under.map(|kind| (kind, style.underline_color.map_or(ink, |c| palette.rgb(c))));
        let through = style.strikethrough.then_some(ink);
        if under.is_some() || through.is_some() {
            lines.push(Ruled {
                columns: run.columns.clone(),
                under,
                through,
            });
        }
    }
    // What is drawn from shapes, in the color of the run it is in.
    let drawn: Vec<(usize, char, [u8; 3])> = (line.shapes.iter())
        .map(|(place, character)| {
            let (byte, column) = line.cells[*place];
            let run = (line.runs.iter()).find(|run| run.bytes.contains(&byte));
            let ink = run.map_or(
                palette.rgb(TerminalColor::Named(NamedColor::Foreground)),
                |run| palette.rgb(run.style.fg),
            );
            (column, *character, ink)
        })
        .collect();
    let row = Row {
        colors,
        italics,
        backgrounds,
    };
    let blank = row.backgrounds.is_empty()
        && drawn.is_empty()
        && lines.is_empty()
        && line.text.chars().all(char::is_whitespace);
    Shaped {
        layout: shaper.shape(&line.text, &row, scale),
        line: line.clone(),
        row,
        drawn,
        lines,
        hash: slots::hash_of(line),
        blank,
        shaping: SHAPINGS.with(|shapings| {
            shapings.set(shapings.get() + 1);
            shapings.get()
        }),
    }
}

/// Draws the lines under and through a row's cells, the row's top at
/// `top` and its baseline `baseline` below that: each `thick` thick, all
/// in device pixels, their edges on the display's pixels.
fn rules(
    scene: &mut impl PaintScene,
    shaped: &Shaped,
    cell: f64,
    top: f64,
    baseline: f64,
    thick: f64,
    inset: (f64, f64),
) {
    for ruled in &shaped.lines {
        let (left, right) = (
            on_pixel(ruled.columns.start as f64 * cell, inset.0),
            on_pixel(ruled.columns.end as f64 * cell, inset.0),
        );
        let across = |scene: &mut _, color: [u8; 3], y: f64| {
            fill(scene, color, Rect::new(left, y, right, y + thick));
        };
        if let Some(color) = ruled.through {
            // Through the middle of a lowercase letter.
            across(scene, color, on_pixel(top + baseline * 0.7, inset.1));
        }
        let Some((kind, color)) = ruled.under else {
            continue;
        };
        let [r, g, b] = color;
        let under = on_pixel(top + baseline + thick, inset.1);
        let stroked = |scene: &mut _, stroke: Stroke, path: &kurbo::BezPath| {
            PaintScene::stroke(
                scene,
                &stroke,
                Affine::IDENTITY,
                Color::from_rgb8(r, g, b),
                None,
                path,
                AntiAliasing::Enabled,
            );
        };
        let middle = under + thick / 2.;
        let straight = || {
            let mut path = kurbo::BezPath::new();
            path.move_to((left, middle));
            path.line_to((right, middle));
            path
        };
        match kind {
            TerminalUnderline::None => {}
            TerminalUnderline::Single => across(scene, color, under),
            TerminalUnderline::Double => {
                across(scene, color, under);
                across(scene, color, under + 2. * thick);
            }
            TerminalUnderline::Dotted => {
                let dots = Stroke::new(thick).with_dashes(0., [thick, thick]);
                stroked(scene, dots, &straight());
            }
            TerminalUnderline::Dashed => {
                let dashes = Stroke::new(thick).with_dashes(0., [3. * thick, 2. * thick]);
                stroked(scene, dashes, &straight());
            }
            TerminalUnderline::Curl => {
                // A wave a cell long, as far above its middle as below.
                let (half, rise) = (cell / 2., 1.5 * thick);
                let mut path = kurbo::BezPath::new();
                let (mut x, mut up) = (left, true);
                path.move_to((x, middle + rise / 2.));
                while x < right {
                    let peak = match up {
                        true => middle - rise,
                        false => middle + 2. * rise,
                    };
                    path.quad_to((x + half / 2., peak), (x + half, middle + rise / 2.));
                    (x, up) = (x + half, !up);
                }
                stroked(scene, Stroke::new(thick), &path);
            }
        }
    }
}

/// A length in the box, moved to the nearest edge of a device pixel of
/// the display, the box itself starting `inset` into one.
fn on_pixel(length: f64, inset: f64) -> f64 {
    (length + inset).round() - inset
}

/// Draws a row's characters that are shapes, the row's top at `top`: each
/// in its cell, `cell` wide and `line` tall, for a font of `font_size`,
/// all in device pixels. `inset` is how far into a device pixel the box
/// itself starts: the shapes' edges are on the display's pixels, not on
/// the box's.
fn shapes(
    scene: &mut impl PaintScene,
    shaped: &Shaped,
    cell: f64,
    top: f64,
    line: f64,
    font_size: f32,
    inset: (f64, f64),
) {
    for (column, character, [r, g, b]) in &shaped.drawn {
        let bounds = drawn_glyphs::Bounds {
            origin: drawn_glyphs::Point {
                x: (inset.0 + *column as f64 * cell) as f32,
                y: (inset.1 + top) as f32,
            },
            size: drawn_glyphs::Size {
                width: cell as f32,
                height: line as f32,
            },
        };
        let at =
            |point: drawn_glyphs::Point<f32>| (point.x as f64 - inset.0, point.y as f64 - inset.1);
        // (The lengths are device pixels already: the edges are snapped
        // to them.)
        drawn_glyphs::glyph_shapes(bounds, *character, font_size, &mut |shape| match shape {
            GlyphShape::Fill { bounds, alpha } => {
                let (left, top) = at(bounds.origin);
                let rect = Rect::new(
                    left,
                    top,
                    left + bounds.size.width as f64,
                    top + bounds.size.height as f64,
                );
                let alpha = (alpha.clamp(0., 1.) * 255.).round() as u8;
                scene.fill(
                    Fill::NonZero,
                    Affine::IDENTITY,
                    Color::from_rgba8(*r, *g, *b, alpha),
                    None,
                    &rect,
                    AntiAliasing::Enabled,
                );
            }
            GlyphShape::RoundedCorner(spec) => {
                let mut path = kurbo::BezPath::new();
                path.move_to(at(spec.start));
                path.line_to(at(spec.curve_start));
                path.curve_to(at(spec.control_a), at(spec.control_b), at(spec.curve_end));
                path.line_to(at(spec.end));
                scene.stroke(
                    &Stroke::new(spec.stroke_width as f64),
                    Affine::IDENTITY,
                    Color::from_rgb8(*r, *g, *b),
                    None,
                    &path,
                    AntiAliasing::Enabled,
                );
            }
            GlyphShape::Diagonal(spec) => {
                let path = kurbo::Line::new(at(spec.start), at(spec.end));
                scene.stroke(
                    &Stroke::new(spec.stroke_width as f64),
                    Affine::IDENTITY,
                    Color::from_rgb8(*r, *g, *b),
                    None,
                    &path,
                    AntiAliasing::Enabled,
                );
            }
        });
    }
}

/// The frame, painted into the element's box.
pub(super) struct Screen {
    state: Rc<State>,
    shaper: Shaper,
    /// The frame's rows shaped, and the row under them while the view is
    /// back in the history.
    rows: Vec<Shaped>,
    /// The scale the rows were shaped at.
    shaped_at: f64,
    /// A row's baseline below its top, at that scale.
    baseline: f32,
    /// Which of the looks given the rows were shaped in.
    styled: u64,
    /// The colors the program had set when the rows were shaped.
    set: Vec<(u16, [u8; 3])>,
    /// The rows drawn, kept as pixels on the window's device, when the page
    /// is painted on one.
    store: Option<RowStore>,
    /// What was painted last, and what it was painted from: painted again
    /// as it is while nothing it was painted from has changed.
    last: Option<(Painted, anyrender::Scene)>,
}

/// Everything a frame of the screen is painted from.
#[derive(PartialEq)]
struct Painted {
    /// The frame's number among the session's.
    seen: u64,
    /// How far into the viewport's top row the view is, while it is back
    /// in the history.
    into: u32,
    size: (u32, u32),
    scale: u64,
    styled: u64,
    cells: (u64, usize, usize),
    origin: (u64, u64),
    focused: bool,
    preedit: String,
    /// The device it was painted from the store on, if it was.
    device: Option<vello::wgpu::Device>,
}

fn fill(scene: &mut impl PaintScene, color: [u8; 3], rect: Rect) {
    let [r, g, b] = color;
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        Color::from_rgb8(r, g, b),
        None,
        &rect,
        AntiAliasing::Enabled,
    );
}

/// Draws a shaped row with its top at `top`, each character's glyphs at
/// its column.
fn glyphs(
    scene: &mut impl PaintScene,
    shaped: &Shaped,
    columns: &[(usize, usize)],
    cell: f64,
    left: f64,
    top: f64,
    baseline: f32,
) {
    let column_of = |byte: usize| {
        let at = columns.partition_point(|(start, _)| *start <= byte);
        columns[at.saturating_sub(1)].1
    };
    for item in shaped.layout.lines().flat_map(|line| line.items()) {
        let PositionedLayoutItem::GlyphRun(run) = item else {
            continue;
        };
        let [r, g, b] = run.style().brush.0;
        let (font, style) = (run.run(), run.style_index());
        // A font with no italic of its own is leaned over. The glyphs'
        // transform is in the page's space, whose y grows downward: the
        // skew that leans their tops to the right is a negative one.
        let leaned = (font.synthesis().skew())
            .map(|degrees| Affine::skew(-degrees.to_radians().tan() as f64, 0.));
        let placed = (font.clusters())
            .filter(|cluster| cluster.style_index() == style && !columns.is_empty())
            .flat_map(|cluster| {
                let x = left + column_of(cluster.text_range().start) as f64 * cell;
                let mut pen = 0.;
                (cluster.glyphs().collect::<Vec<_>>())
                    .into_iter()
                    .map(move |glyph| {
                        let placed = anyrender::Glyph {
                            id: glyph.id as _,
                            x: x as f32 + pen + glyph.x,
                            y: baseline + glyph.y,
                        };
                        pen += glyph.advance;
                        placed
                    })
            });
        scene.draw_glyphs(
            font.font(),
            font.font_size(),
            anyrender::GlyphPixelSnap::Hinted,
            &[],
            kurbo::Vec2::default(),
            Fill::NonZero,
            &anyrender::Paint::from(Color::from_rgb8(r, g, b)),
            1.0,
            Affine::translate((0., top)),
            leaned,
            placed,
            AntiAliasing::Enabled,
        );
    }
}

/// What every row of a frame is drawn with, in device pixels.
pub(super) struct Pen {
    /// The grid's width.
    pub(super) width: f64,
    /// A cell's width, and a row's height (whole: [`row_px`]).
    cell: f64,
    pub(super) line: f64,
    /// A row's baseline below its top.
    baseline: f32,
    font_px: f32,
    /// How far into a device pixel the box starts, across and down.
    inset: (f64, f64),
    background: [u8; 3],
    selection: [u8; 3],
}

/// Draws one row with its top at `top`: its own ground, the backgrounds of
/// its runs, the part of the selection on it (`selected`, as columns), its
/// glyphs, the characters drawn as shapes, and the lines under and through
/// it. Nothing is drawn outside the row: the row is a strip of the grid
/// whatever is beside it (`docs/terminal-row-texture-design.md` §3.5).
pub(super) fn paint_row(
    scene: &mut impl PaintScene,
    pen: &Pen,
    shaped: &Shaped,
    selected: Option<std::ops::Range<usize>>,
    top: f64,
) {
    let Pen {
        cell, line, inset, ..
    } = *pen;
    // (Edges on the display's pixels: two fills that meet part of a pixel
    // in leave a line between them.)
    let (upper, lower) = (on_pixel(top, inset.1), on_pixel(top + line, inset.1));
    let cells = |from: usize, to: usize| {
        Rect::new(
            on_pixel(from as f64 * cell, inset.0),
            upper,
            on_pixel(to as f64 * cell, inset.0),
            lower,
        )
    };
    let strip = Rect::new(0., upper, pen.width, lower);
    scene.push_clip_layer(Fill::NonZero, Affine::IDENTITY, &strip);
    fill(scene, pen.background, strip);
    for (columns, color) in &shaped.row.backgrounds {
        fill(scene, *color, cells(columns.start, columns.end));
    }
    if let Some(columns) = selected {
        fill(scene, pen.selection, cells(columns.start, columns.end));
    }
    glyphs(
        scene,
        shaped,
        &shaped.line.cells,
        cell,
        0.,
        top,
        pen.baseline,
    );
    shapes(scene, shaped, cell, top, line, pen.font_px, inset);
    // How thick a line under or through text is.
    let thick = (pen.font_px as f64 / 14.).round().max(1.);
    rules(scene, shaped, cell, top, pen.baseline as f64, thick, inset);
    scene.pop_layer();
}

/// The columns of row `row` a selection covers, on a grid `columns` wide:
/// whole rows between its ends, both inclusive.
fn selected_columns(
    selection: &TerminalSelection,
    row: usize,
    columns: usize,
) -> Option<std::ops::Range<usize>> {
    if !(selection.start.row..=selection.end.row).contains(&row) {
        return None;
    }
    let from = match row == selection.start.row {
        true => selection.start.col,
        false => 0,
    };
    let to = match row == selection.end.row {
        true => selection.end.col + 1,
        false => columns,
    };
    Some(from..to)
}

/// A row of the frame being painted: its place among the rows shaped, the
/// columns of the selection on it, and its top in the grid in device
/// pixels.
struct Shown {
    index: usize,
    selected: Option<std::ops::Range<usize>>,
    top: f64,
}

impl horizon_ui::blitz_dom::Widget for Screen {
    fn paint(
        &mut self,
        context: &mut dyn anyrender::RenderContext,
        _styles: &horizon_ui::blitz_dom::node::ComputedStyles,
        width: u32,
        height: u32,
        scale: f64,
    ) -> anyrender::Scene {
        let state = self.state.clone();
        let look = state.look.borrow();
        let look = &*look;
        let mut scene = anyrender::Scene::new();
        // Another font or size: nothing shaped before holds.
        if self.styled != state.restyled.get() {
            self.styled = state.restyled.get();
            self.shaper = Shaper::with_font(&look.font_family, look.font_size);
            self.shaped_at = 0.;
        }
        let whole = Rect::new(0., 0., width as f64, height as f64);
        let frame = state.frame.borrow();
        let Some(frame) = frame.as_ref() else {
            fill(&mut scene, look.background, whole);
            return scene;
        };
        let device = (context.renderer_specific_context())
            .and_then(|context| context.downcast::<anyrender_vello::DeviceHandle>().ok());
        // Back in the history: the rows moved up by the part of a row the
        // view is into the viewport's top one, and the row under them in
        // view; no cursor (`docs/terminal-scrollback-design.md` §3.2).
        let into = match frame.back > 0 {
            true => self.state.into.get(),
            false => 0.,
        };
        let (cells, origin) = (self.state.cells.get(), self.state.origin.get());
        let painted = Painted {
            seen: self.state.seen.get(),
            into: into.to_bits(),
            size: (width, height),
            scale: scale.to_bits(),
            styled: self.styled,
            cells: (cells.0.to_bits(), cells.1, cells.2),
            origin: (origin.0.to_bits(), origin.1.to_bits()),
            focused: self.state.focused.get(),
            preedit: self.state.preedit.borrow().clone(),
            device: device.as_ref().map(|handle| handle.device.clone()),
        };
        let unchanged = (self.last.as_ref()).is_some_and(|(before, _)| *before == painted);
        if unchanged
            && self.state.painted_beside_kept.get() == 0
            && let Some((_, scene)) = &self.last
        {
            return scene.clone();
        }
        let palette = Palette {
            look,
            set: &frame.palette_overrides,
        };
        fill(&mut scene, palette.background(), whole);
        // Other colors set by the program: nothing shaped before holds.
        if self.set != frame.palette_overrides {
            self.set = frame.palette_overrides.clone();
            self.shaped_at = 0.;
        }
        let (cell, line) = (cells.0 * scale, row_px(look.line_height, scale));
        let font_px = look.font_size * scale as f32;
        let inset = ((origin.0 * scale).fract(), (origin.1 * scale).fract());
        if self.shaped_at != scale {
            self.rows.clear();
            self.shaped_at = scale;
            self.baseline =
                (self.shaper).baseline(scale as f32, row_height(look.line_height, scale));
        }
        let below = frame.below.as_ref().filter(|_| into > 0.);
        self.shape_rows(frame.lines.iter().chain(below), scale, palette);
        let shift = scroll_shift(into, line);
        let shown: Vec<Shown> = (0..self.rows.len())
            .map(|index| Shown {
                index,
                selected: (frame.selection.as_ref())
                    .and_then(|selection| selected_columns(selection, index, cells.1)),
                top: index as f64 * line - shift,
            })
            .collect();
        let pen = Pen {
            width: width as f64,
            cell,
            line,
            baseline: self.baseline,
            font_px,
            inset,
            background: palette.background(),
            selection: look.selection,
        };
        let ground = Ground {
            styled: self.styled,
            set: frame.palette_overrides.clone(),
            scale: scale.to_bits(),
            cell: cell.to_bits(),
            inset: (inset.0.to_bits(), inset.1.to_bits()),
        };
        let stored = device.and_then(|device| {
            let wanted: Vec<Wanted<'_>> = (shown.iter())
                .map(|row| Wanted {
                    shaped: &self.rows[row.index],
                    selected: row.selected.clone(),
                    top: row.top,
                })
                .collect();
            // The visible rows, the one a part of which a scroll shows, and
            // a quarter of a screen for rows just scrolled away and back.
            // Every terminal's store is in the renderer's one image atlas.
            let rows = cells.2 as u32;
            let capacity = rows + 1 + rows / 4 + 1;
            let greatest = device.device.limits().max_texture_dimension_2d;
            let layout = slots::Layout::for_rows(capacity, width, line as u32, greatest)?;
            if !(self.store.as_ref()).is_some_and(|store| store.is(&device, &layout)) {
                if let Some(store) = self.store.take() {
                    store.release(context);
                }
                self.store = RowStore::new(context, &device, layout);
            }
            let store = self.store.as_mut()?;
            store.paint(&mut scene, &pen, &ground, &wanted, height as f64, unchanged)
        });
        (self.state.painted_beside_kept).set(stored.unwrap_or(0));
        let stored = stored.is_some();
        self.state.painted_from_kept.set(stored);
        if !stored {
            scene.push_clip_layer(Fill::NonZero, Affine::IDENTITY, &whole);
            for row in &shown {
                let shaped = &self.rows[row.index];
                paint_row(&mut scene, &pen, shaped, row.selected.clone(), row.top);
            }
            scene.pop_layer();
        }
        if frame.back == 0
            && let Some(cursor) = frame.cursor
        {
            self.paint_cursor(&mut scene, &pen, cursor, palette, scale);
        }
        self.last = Some((painted, scene.clone()));
        scene
    }

    /// The renderer the page was painted with is gone, and the texture the
    /// rows were kept in with it.
    fn destroy_surfaces(&mut self) {
        self.store = None;
        self.last = None;
        self.state.painted_beside_kept.set(0);
    }
}

impl Screen {
    /// The screen of `state`'s session, before anything of it is drawn.
    pub(super) fn new(state: Rc<State>) -> Self {
        let (family, size) = {
            let look = state.look.borrow();
            (look.font_family.clone(), look.font_size)
        };
        Self {
            state,
            shaper: Shaper::with_font(&family, size),
            rows: Vec::new(),
            shaped_at: 0.,
            baseline: 0.,
            // (The first paint takes the look as it is then.)
            styled: u64::MAX,
            set: Vec::new(),
            store: None,
            last: None,
        }
    }

    /// Shapes the frame's `lines` into `self.rows`, a row drawn before not
    /// again, wherever it is now: output that scrolls moves every row up,
    /// scrolling back moves them down, and a program can scroll part of the
    /// screen. A row is found among those shaped before by its line's hash
    /// (`Shaped::hash`) and checked against the line.
    fn shape_rows<'a>(
        &mut self,
        lines: impl Iterator<Item = &'a TerminalLine>,
        scale: f64,
        palette: Palette,
    ) {
        let mut before: std::collections::HashMap<u64, Vec<Shaped>> =
            std::collections::HashMap::new();
        for shaped in std::mem::take(&mut self.rows) {
            before.entry(shaped.hash).or_default().push(shaped);
        }
        for wanted in lines {
            let found = before.get_mut(&slots::hash_of(wanted)).and_then(|alike| {
                let at = alike.iter().position(|shaped| shaped.line == *wanted)?;
                Some(alike.swap_remove(at))
            });
            let shaped =
                found.unwrap_or_else(|| shape(wanted, &mut self.shaper, scale as f32, palette));
            self.rows.push(shaped);
        }
    }

    /// Draws the cursor over the rows, or what the input method is
    /// composing at it.
    fn paint_cursor(
        &mut self,
        scene: &mut anyrender::Scene,
        pen: &Pen,
        cursor: horizon_terminal_core::TerminalCursor,
        palette: Palette,
        scale: f64,
    ) {
        let Pen {
            cell, line, inset, ..
        } = *pen;
        // (Edges on the display's pixels: two fills that meet part of a
        // pixel in leave a line between them.)
        let cells = |row: usize, from: usize, to: usize| {
            Rect::new(
                on_pixel(from as f64 * cell, inset.0),
                on_pixel(row as f64 * line, inset.1),
                on_pixel(to as f64 * cell, inset.0),
                on_pixel((row + 1) as f64 * line, inset.1),
            )
        };
        let place = cells(cursor.row, cursor.col, cursor.col + 1);
        let [r, g, b] = palette.cursor();
        let preedit = self.state.preedit.borrow();
        if !preedit.is_empty() {
            // What is being composed, over the cells from the cursor,
            // underlined.
            let composing = TerminalLine::of(&preedit, TerminalStyle::default());
            let shaped = shape(&composing, &mut self.shaper, scale as f32, palette);
            let wide = shaped.line.width();
            let over = cells(cursor.row, cursor.col, cursor.col + wide);
            fill(scene, palette.background(), over);
            glyphs(
                scene,
                &shaped,
                &shaped.line.cells,
                cell,
                place.x0,
                place.y0,
                self.baseline,
            );
            let under = Rect::new(over.x0, over.y1 - 1.5 * scale, over.x1, over.y1);
            fill(scene, palette.cursor(), under);
        } else if !self.state.focused.get() || cursor.shape == TerminalCursorShape::HollowBlock {
            // Without the focus, or where the program asks for it, the
            // cursor's outline.
            scene.stroke(
                &Stroke::new(scale),
                Affine::IDENTITY,
                Color::from_rgb8(r, g, b),
                None,
                &place.inset(-scale / 2.),
                AntiAliasing::Enabled,
            );
        } else {
            let shape = match cursor.shape {
                TerminalCursorShape::Underline => {
                    Rect::new(place.x0, place.y1 - 2. * scale, place.x1, place.y1)
                }
                TerminalCursorShape::Beam => {
                    Rect::new(place.x0, place.y0, place.x0 + 2. * scale, place.y1)
                }
                _ => place,
            };
            scene.fill(
                Fill::NonZero,
                Affine::IDENTITY,
                Color::from_rgba8(r, g, b, 0xc0),
                None,
                &shape,
                AntiAliasing::Enabled,
            );
        }
    }
}
