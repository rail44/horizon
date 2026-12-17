//! A picture's commands as they are written: anyrender's own types, each
//! field of them. What is written is read by the order its values are in,
//! and anyrender's own form of three of the commands does not go by one:
//! it leaves `anti_aliasing` out where it is what it is by default, and
//! reads `pixel_snap` by what is found there.

use anyrender::recording::{
    BoxShadowCommand, ClipCommand, FillCommand, GlyphRunCommand, LayerCommand, MaskLayerCommand,
    StrokeCommand,
};
use anyrender::{AntiAliasing, Glyph, GlyphPixelSnap, NormalizedCoord};
use peniko::kurbo::{Affine, BezPath, Stroke, Vec2};
use peniko::{Fill, Style};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::{Brush, Command, FontRef, NoImage};

#[derive(Serialize, Deserialize)]
#[serde(remote = "Command")]
enum Form {
    PushLayer(LayerCommand<NoImage>),
    PushClipLayer(ClipCommand),
    PushMaskLayer(MaskLayerCommand),
    PopLayer,
    Stroke(#[serde(with = "StrokeForm")] StrokeCommand<Brush>),
    Fill(#[serde(with = "FillForm")] FillCommand<Brush>),
    GlyphRun(#[serde(with = "GlyphRunForm")] GlyphRunCommand<FontRef, Brush>),
    BoxShadow(BoxShadowCommand),
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "StrokeCommand<Brush>")]
struct StrokeForm {
    style: Stroke,
    transform: Affine,
    brush: Brush,
    brush_transform: Option<Affine>,
    shape: BezPath,
    anti_aliasing: AntiAliasing,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "FillCommand<Brush>")]
struct FillForm {
    fill: Fill,
    transform: Affine,
    brush: Brush,
    brush_transform: Option<Affine>,
    shape: BezPath,
    anti_aliasing: AntiAliasing,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "GlyphRunCommand<FontRef, Brush>")]
struct GlyphRunForm {
    font_data: FontRef,
    font_size: f32,
    pixel_snap: GlyphPixelSnap,
    normalized_coords: Vec<NormalizedCoord>,
    embolden: Vec2,
    style: Style,
    brush: Brush,
    brush_alpha: f32,
    transform: Affine,
    glyph_transform: Option<Affine>,
    glyphs: Vec<Glyph>,
    anti_aliasing: AntiAliasing,
}

struct Written<'a>(&'a Command);

impl Serialize for Written<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        Form::serialize(self.0, serializer)
    }
}

#[derive(Deserialize)]
struct Read(#[serde(with = "Form")] Command);

pub fn serialize<S: Serializer>(commands: &[Command], serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_seq(commands.iter().map(Written))
}

pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<Command>, D::Error> {
    let read = Vec::<Read>::deserialize(deserializer)?;
    Ok(read.into_iter().map(|Read(command)| command).collect())
}
