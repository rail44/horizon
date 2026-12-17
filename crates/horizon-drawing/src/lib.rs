//! What crosses between the host and a program that draws an element of an
//! extension's view (`horizon:ui/drawing`), over the program's standard
//! input and output: the draw commands of each picture one way, and what
//! the element's person does to it the other.
//!
//! A message is its values as `postcard` writes them, after its length as a
//! little-endian `u32`. Nothing in it says what it is a message of: the
//! host and the program are built together, from the same types.
//!
//! Places and sizes are in CSS pixels from the element's corner, but for a
//! picture's and [`ToProgram::Shown`]'s, which are in the display's.

use std::collections::{HashMap, HashSet};
use std::io::{self, Read};
use std::sync::Arc;

use anyrender::recording::{
    FillCommand, GlyphRunCommand, LayerCommand, RenderCommand, Scene, StrokeCommand,
};
use peniko::{Blob, Color, FontData, Gradient, ImageAlphaType, ImageBrush, ImageData, ImageFormat};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

mod commands;

/// The longest a message may be: a longer one is the end of what is read.
pub const MESSAGE_LIMIT: usize = 256 << 20;

/// The most bytes a font or an image may have, to be sent with what else
/// its message says.
const DATA_LIMIT: usize = MESSAGE_LIMIT - 64;

/// What the host tells the program.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ToProgram {
    /// The element's size in the display's pixels, and how many of them a
    /// CSS pixel is: said before anything else, and as it changes.
    Shown {
        width: u32,
        height: u32,
        scale: f32,
    },
    /// The last picture has been painted: until then the program sends no
    /// other.
    Painted,
    /// Whether the keys go to the element.
    Focus(bool),
    Pointer(Pointer),
    Wheel(Wheel),
    Key(Key),
    Ime(Ime),
    /// The clipboard's text, after [`FromProgram::WantsPaste`] or by the
    /// host's own paste.
    Paste(String),
    /// The extension's own words (`drawing.tell`).
    Told(String),
}

/// What the program tells the host.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum FromProgram {
    /// A font, before the first picture that names it.
    Font {
        id: u64,
        #[serde(with = "serde_bytes")]
        bytes: Vec<u8>,
    },
    /// An image, before the first picture that names it.
    Image {
        id: u64,
        format: ImageFormat,
        alpha: ImageAlphaType,
        width: u32,
        height: u32,
        #[serde(with = "serde_bytes")]
        bytes: Vec<u8>,
    },
    /// No picture from here on names an image sent before.
    ForgetImages,
    /// The element's whole picture, in place of the one before. The next
    /// waits for [`ToProgram::Painted`].
    Picture {
        #[serde(with = "commands")]
        commands: Vec<Command>,
    },
    /// The pointer's shape over the element, as CSS names it.
    Cursor(Option<String>),
    /// Where text is being edited, as x, y, width and height: nowhere
    /// while what has the program's focus takes none.
    EditedAt(Option<[f32; 4]>),
    /// Text for the clipboard.
    Copy(String),
    /// The clipboard's text is wanted.
    WantsPaste,
    /// The program's words to the extension (`drawing.told`).
    Told(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PointerKind {
    Move,
    Down,
    Up,
    Cancel,
    /// Out of the element.
    Leave,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pointer {
    pub kind: PointerKind,
    pub x: f32,
    pub y: f32,
    /// As the DOM's `button` and `buttons`.
    pub button: u8,
    pub buttons: u8,
    /// `keyboard_types::Modifiers`' bits.
    pub modifiers: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Turned {
    Lines(f64, f64),
    Pixels(f64, f64),
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Wheel {
    pub by: Turned,
    /// A scroll the system carries on after the fingers lift.
    pub momentum: bool,
    pub x: f32,
    pub y: f32,
    pub modifiers: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Key {
    pub down: bool,
    /// As the DOM's `key` and `code`.
    pub key: String,
    pub code: String,
    pub modifiers: u32,
    pub repeat: bool,
    /// The text the key types, if it types some.
    pub text: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Ime {
    Enabled,
    /// What is composed, and the part of it the caret is over, in bytes.
    Preedit(String, Option<(usize, usize)>),
    Commit(String),
    DeleteSurrounding {
        before: usize,
        after: usize,
    },
    Disabled,
}

/// `message` as it is written.
pub fn encoded(message: &impl Serialize) -> Vec<u8> {
    let mut bytes = postcard::to_extend(message, vec![0; 4]).expect("a message has a form");
    let length = u32::try_from(bytes.len() - 4).expect("a message is shorter than 4 GiB");
    bytes[..4].copy_from_slice(&length.to_le_bytes());
    bytes
}

/// The next message of `from`: none once it has ended.
pub fn read<T: DeserializeOwned>(from: &mut impl Read) -> io::Result<Option<T>> {
    let mut length = [0; 4];
    match from.read_exact(&mut length) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(error),
    }
    let length = u32::from_le_bytes(length) as usize;
    if length > MESSAGE_LIMIT {
        return Err(io::Error::other(format!("a message of {length} bytes")));
    }
    let mut bytes = vec![0; length];
    from.read_exact(&mut bytes)?;
    (postcard::from_bytes(&bytes).map(Some)).map_err(io::Error::other)
}

/// A draw command as it crosses: its fonts and images by their numbers,
/// and a layer without its filters.
pub type Command = RenderCommand<FontRef, Brush, NoImage>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct FontRef {
    pub id: u64,
    /// Which of the fonts of a collection.
    pub index: u32,
}

/// What a shape is filled with. A pattern, or a texture of the program's
/// renderer, does not cross: it is drawn as nothing.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Brush {
    Solid(Color),
    Gradient(Gradient),
    Image(ImageBrush<u64>),
}

/// No image of a filter's crosses.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum NoImage {}

/// `command` with its fonts and brushes given another form. Its filters
/// are left out; a run of glyphs whose font has no other form is none.
fn mapped<F, B, I, G, C, J>(
    command: RenderCommand<F, B, I>,
    font: impl FnOnce(F) -> Option<G>,
    brush: impl FnOnce(B) -> C,
) -> Option<RenderCommand<G, C, J>> {
    Some(match command {
        RenderCommand::PushLayer(layer) => RenderCommand::PushLayer(LayerCommand {
            fill: layer.fill,
            blend: layer.blend,
            alpha: layer.alpha,
            transform: layer.transform,
            clip: layer.clip,
            filter: None,
            backdrop_filter: None,
        }),
        RenderCommand::PushClipLayer(clip) => RenderCommand::PushClipLayer(clip),
        RenderCommand::PushMaskLayer(mask) => RenderCommand::PushMaskLayer(mask),
        RenderCommand::PopLayer => RenderCommand::PopLayer,
        RenderCommand::BoxShadow(shadow) => RenderCommand::BoxShadow(shadow),
        RenderCommand::Stroke(stroke) => RenderCommand::Stroke(StrokeCommand {
            style: stroke.style,
            transform: stroke.transform,
            brush: brush(stroke.brush),
            brush_transform: stroke.brush_transform,
            shape: stroke.shape,
            anti_aliasing: stroke.anti_aliasing,
        }),
        RenderCommand::Fill(fill) => RenderCommand::Fill(FillCommand {
            fill: fill.fill,
            transform: fill.transform,
            brush: brush(fill.brush),
            brush_transform: fill.brush_transform,
            shape: fill.shape,
            anti_aliasing: fill.anti_aliasing,
        }),
        RenderCommand::GlyphRun(run) => RenderCommand::GlyphRun(GlyphRunCommand {
            font_data: font(run.font_data)?,
            font_size: run.font_size,
            pixel_snap: run.pixel_snap,
            normalized_coords: run.normalized_coords,
            embolden: run.embolden,
            style: run.style,
            brush: brush(run.brush),
            brush_alpha: run.brush_alpha,
            transform: run.transform,
            glyph_transform: run.glyph_transform,
            glyphs: run.glyphs,
            anti_aliasing: run.anti_aliasing,
        }),
    })
}

/// The program's end of the pictures: which fonts and images the host has
/// been sent, and the last picture.
#[derive(Default)]
pub struct Sending {
    fonts: HashSet<u64>,
    images: HashSet<u64>,
    /// Whether the host is yet to be told that it needs none of the images
    /// it has.
    forgotten: bool,
    last: Vec<Command>,
}

impl Sending {
    /// Has the host let go of the images it was sent, before the next
    /// picture: another page's are others.
    pub fn forget_images(&mut self) {
        self.forgotten |= !self.images.is_empty();
        self.images.clear();
    }

    /// What is to be written for the host to show `scene`: nothing where it
    /// is the last one again. A font or an image too large to be sent is
    /// left out of it.
    pub fn picture(&mut self, scene: Scene) -> Vec<FromProgram> {
        let mut messages = Vec::new();
        if std::mem::take(&mut self.forgotten) {
            messages.push(FromProgram::ForgetImages);
        }
        let mut commands = Vec::new();
        for command in scene.commands {
            let mut images = Vec::new();
            let mut fonts = Vec::new();
            commands.extend(mapped(
                command,
                |font: FontData| {
                    if font.data.data().len() > DATA_LIMIT {
                        return None;
                    }
                    let id = font.data.id();
                    if self.fonts.insert(id) {
                        fonts.push(FromProgram::Font {
                            id,
                            bytes: font.data.data().to_vec(),
                        });
                    }
                    Some(FontRef {
                        id,
                        index: font.index,
                    })
                },
                |paint| match paint {
                    anyrender::Paint::Solid(color) => Brush::Solid(color),
                    anyrender::Paint::Gradient(gradient) => Brush::Gradient(gradient),
                    anyrender::Paint::Image(brush)
                        if brush.image.data.data().len() > DATA_LIMIT =>
                    {
                        Brush::Solid(Color::TRANSPARENT)
                    }
                    anyrender::Paint::Image(brush) => {
                        let image = brush.image;
                        let id = image.data.id();
                        if self.images.insert(id) {
                            images.push(FromProgram::Image {
                                id,
                                format: image.format,
                                alpha: image.alpha_type,
                                width: image.width,
                                height: image.height,
                                bytes: image.data.data().to_vec(),
                            });
                        }
                        Brush::Image(ImageBrush {
                            image: id,
                            sampler: brush.sampler,
                        })
                    }
                    anyrender::Paint::Resource(_)
                    | anyrender::Paint::Custom(_)
                    | anyrender::Paint::Pattern(_) => Brush::Solid(Color::TRANSPARENT),
                },
            ));
            messages.extend(fonts);
            messages.extend(images);
        }
        if commands != self.last {
            self.last.clone_from(&commands);
            messages.push(FromProgram::Picture { commands });
        }
        messages
    }
}

/// The host's end of the pictures: the fonts and images it was sent.
#[derive(Default)]
pub struct Receiving {
    fonts: HashMap<u64, Blob<u8>>,
    images: HashMap<u64, ImageData>,
}

impl Receiving {
    pub fn font(&mut self, id: u64, bytes: Vec<u8>) {
        self.fonts.insert(id, Blob::new(Arc::new(bytes)));
    }

    /// Lets go of every image.
    pub fn forget_images(&mut self) {
        self.images.clear();
    }

    /// Keeps an image, unless its bytes are not as many as its size takes.
    pub fn image(
        &mut self,
        id: u64,
        format: ImageFormat,
        alpha_type: ImageAlphaType,
        (width, height): (u32, u32),
        bytes: Vec<u8>,
    ) {
        if format.size_in_bytes(width, height) != Some(bytes.len()) {
            return;
        }
        let image = ImageData {
            data: Blob::new(Arc::new(bytes)),
            format,
            alpha_type,
            width,
            height,
        };
        self.images.insert(id, image);
    }

    /// The scene `commands` draw, safe to put among others: each layer it
    /// opens is closed in it, and it closes none it did not open. What
    /// names a font or an image that was not sent draws nothing.
    pub fn scene(&self, commands: Vec<Command>) -> Scene {
        let mut scene = Scene::new();
        let mut open = 0usize;
        for command in commands {
            match &command {
                RenderCommand::PushLayer(_)
                | RenderCommand::PushClipLayer(_)
                | RenderCommand::PushMaskLayer(_) => open += 1,
                RenderCommand::PopLayer if open == 0 => continue,
                RenderCommand::PopLayer => open -= 1,
                _ => {}
            }
            scene.commands.extend(mapped(
                command,
                |font: FontRef| {
                    let data = self.fonts.get(&font.id)?.clone();
                    Some(FontData::new(data, font.index))
                },
                |brush| match brush {
                    Brush::Solid(color) => anyrender::Paint::Solid(color),
                    Brush::Gradient(gradient) => anyrender::Paint::Gradient(gradient),
                    Brush::Image(brush) => match self.images.get(&brush.image) {
                        Some(image) => anyrender::Paint::Image(ImageBrush {
                            image: image.clone(),
                            sampler: brush.sampler,
                        }),
                        None => anyrender::Paint::Solid(Color::TRANSPARENT),
                    },
                },
            ));
        }
        (scene.commands).extend(std::iter::repeat_n(RenderCommand::PopLayer, open));
        scene
    }
}

#[cfg(test)]
mod tests;
