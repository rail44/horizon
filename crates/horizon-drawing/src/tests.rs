use anyrender::recording::{BoxShadowCommand, ClipCommand, MaskLayerCommand};
use anyrender::{AntiAliasing, BoxShadowKind, Glyph, GlyphPixelSnap, MaskMode, PaintScene as _};
use peniko::kurbo::{Affine, Rect, Shape as _, Stroke};
use peniko::{Fill, ImageSampler};

use super::*;

fn image() -> ImageData {
    ImageData {
        data: Blob::new(Arc::new(vec![7; 16])),
        format: ImageFormat::Rgba8,
        alpha_type: ImageAlphaType::Alpha,
        width: 2,
        height: 2,
    }
}

/// A scene with a clip, a color and an image.
fn scene() -> Scene {
    let mut scene = Scene::new();
    let whole = Rect::new(0., 0., 10., 10.);
    scene.push_clip_layer(Fill::NonZero, Affine::IDENTITY, &whole);
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        Color::from_rgb8(1, 2, 3),
        None,
        &whole,
        AntiAliasing::Enabled,
    );
    let image = ImageBrush {
        image: image(),
        sampler: ImageSampler::default(),
    };
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        anyrender::Paint::Image(image.as_ref()),
        None,
        &whole,
        AntiAliasing::Enabled,
    );
    scene.pop_layer();
    scene
}

/// What `messages` are once written and read again.
fn crossed(messages: &[FromProgram]) -> Vec<FromProgram> {
    let written: Vec<u8> = messages.iter().flat_map(encoded).collect();
    let mut from = &written[..];
    std::iter::from_fn(|| read(&mut from).unwrap()).collect()
}

#[test]
fn a_picture_crosses_and_an_image_crosses_once() {
    let (mut sending, mut receiving) = (Sending::default(), Receiving::default());
    let drawn = Scene {
        commands: scene().commands,
        ..Scene::new()
    };
    let messages = crossed(&sending.picture(drawn.clone()));
    let [
        FromProgram::Image {
            id,
            format,
            alpha,
            width,
            height,
            bytes,
        },
        FromProgram::Picture { commands },
    ] = &messages[..]
    else {
        panic!("{messages:?}");
    };
    receiving.image(*id, *format, *alpha, (*width, *height), bytes.clone());
    let shown = receiving.scene(commands.clone());
    assert_eq!(shown.commands.len(), drawn.commands.len());
    assert_eq!(shown.commands[..2], drawn.commands[..2]);
    let RenderCommand::Fill(FillCommand {
        brush: anyrender::Paint::Image(brush),
        ..
    }) = &shown.commands[2]
    else {
        panic!("{:?}", shown.commands[2]);
    };
    assert_eq!(brush.image.data.data(), image().data.data());

    // The same again is nothing, and another names the image it has.
    assert!(sending.picture(drawn.clone()).is_empty());
    let mut more = drawn;
    more.commands.remove(1);
    std::assert_matches!(sending.picture(more)[..], [FromProgram::Picture { .. }]);
}

/// Let go of, an image is sent again with the next picture that names it.
#[test]
fn an_image_let_go_of_is_sent_again() {
    let (mut sending, mut receiving) = (Sending::default(), Receiving::default());
    let drawn = || Scene {
        commands: scene().commands,
        ..Scene::new()
    };
    sending.forget_images();
    let first = sending.picture(drawn());
    std::assert_matches!(
        first[..],
        [FromProgram::Image { .. }, FromProgram::Picture { .. }]
    );
    sending.forget_images();
    let second = crossed(&sending.picture(drawn()));
    std::assert_matches!(
        second[..],
        [
            FromProgram::ForgetImages,
            FromProgram::Image { .. },
            FromProgram::Picture { .. }
        ]
    );
    receiving.image(
        1,
        ImageFormat::Rgba8,
        ImageAlphaType::Alpha,
        (2, 2),
        vec![7; 16],
    );
    receiving.forget_images();
    assert!(receiving.images.is_empty());
}

/// An image whose message would be too long to be read is left out, and
/// the rest of the picture is drawn.
#[test]
fn an_image_too_large_to_be_sent_is_left_out() {
    let side = 8192;
    let image = ImageBrush {
        image: ImageData {
            data: Blob::new(Arc::new(vec![0; MESSAGE_LIMIT])),
            format: ImageFormat::Rgba8,
            alpha_type: ImageAlphaType::Alpha,
            width: side,
            height: side,
        },
        sampler: ImageSampler::default(),
    };
    let mut drawn = scene();
    drawn.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        anyrender::Paint::Image(image.as_ref()),
        None,
        &Rect::new(0., 0., 10., 10.),
        AntiAliasing::Enabled,
    );
    let messages = Sending::default().picture(drawn);
    let [
        FromProgram::Image { width: 2, .. },
        FromProgram::Picture { commands },
    ] = &messages[..]
    else {
        panic!("{} messages", messages.len());
    };
    let Some(RenderCommand::Fill(last)) = commands.last() else {
        panic!("{commands:?}");
    };
    assert_eq!(last.brush, Brush::Solid(Color::TRANSPARENT));
}

/// Each kind of command is read as it was written, the fields anyrender's
/// own form leaves out or guesses at too.
#[test]
fn each_command_is_read_as_it_was_written() {
    let shape = || Rect::new(0.1, 0.2, 10.3, 10.4).to_path(0.1);
    let transform = Affine::new([1., 0.1, 0.2, 1., 0.3, -4.]);
    let gradient = Gradient::new_linear((0., 0.), (0., 10.))
        .with_stops([Color::from_rgb8(1, 2, 3), Color::from_rgba8(4, 5, 6, 7)]);
    let image = ImageBrush {
        image: 7,
        sampler: ImageSampler::default(),
    };
    let mut commands: Vec<Command> = vec![
        RenderCommand::PushLayer(LayerCommand {
            fill: Fill::EvenOdd,
            blend: peniko::Mix::Multiply.into(),
            alpha: 0.5,
            transform,
            clip: shape(),
            filter: None,
            backdrop_filter: None,
        }),
        RenderCommand::PushClipLayer(ClipCommand {
            fill: Fill::NonZero,
            transform,
            clip: shape(),
        }),
        RenderCommand::PushMaskLayer(MaskLayerCommand {
            fill: Fill::NonZero,
            mode: MaskMode::Luminance,
            transform,
            clip: shape(),
        }),
        RenderCommand::PopLayer,
        RenderCommand::BoxShadow(BoxShadowCommand {
            transform,
            box_shape: Rect::new(0., 0., 5., 5.).into(),
            offset: (1., 2.).into(),
            spread: 3.,
            std_dev: 4.,
            color: Color::BLACK,
            kind: BoxShadowKind::Outset,
        }),
    ];
    for anti_aliasing in [AntiAliasing::Enabled, AntiAliasing::Disabled] {
        commands.extend([
            RenderCommand::Stroke(StrokeCommand {
                style: Stroke::new(2.).with_dashes(1., [3., 4.]),
                transform,
                brush: Brush::Gradient(gradient.clone()),
                brush_transform: Some(transform),
                shape: shape(),
                anti_aliasing,
            }),
            RenderCommand::Fill(FillCommand {
                fill: Fill::EvenOdd,
                transform,
                brush: Brush::Image(image),
                brush_transform: None,
                shape: shape(),
                anti_aliasing,
            }),
        ]);
        for pixel_snap in [
            GlyphPixelSnap::Hinted,
            GlyphPixelSnap::Baseline,
            GlyphPixelSnap::None,
        ] {
            commands.push(RenderCommand::GlyphRun(GlyphRunCommand {
                font_data: FontRef { id: 1, index: 2 },
                font_size: 13.5,
                pixel_snap,
                normalized_coords: vec![-3, 400],
                embolden: (0.5, 0.).into(),
                style: Fill::NonZero.into(),
                brush: Brush::Solid(Color::from_rgb8(8, 9, 10)),
                brush_alpha: 0.9,
                transform,
                glyph_transform: Some(transform),
                glyphs: vec![Glyph {
                    id: 70_000,
                    x: 1.5,
                    y: -2.5,
                }],
                anti_aliasing,
            }));
        }
    }
    let picture = [FromProgram::Picture { commands }];
    assert_eq!(crossed(&picture), picture);
}

/// What a program sends is put among the host's own commands: a layer it
/// leaves open, or closes without having opened, is not left to them.
#[test]
fn the_layers_of_a_picture_are_closed_in_it() {
    let layers = |commands: &[RenderCommand]| -> i32 {
        (commands.iter())
            .map(|command| match command {
                RenderCommand::PushClipLayer(_) => 1,
                RenderCommand::PopLayer => -1,
                _ => 0,
            })
            .sum()
    };
    let mut commands = match Sending::default().picture(scene()).pop() {
        Some(FromProgram::Picture { commands }) => commands,
        other => panic!("{other:?}"),
    };
    commands.pop();
    let open = Receiving::default().scene(commands.clone());
    assert_eq!(layers(&open.commands), 0);
    commands.insert(0, RenderCommand::PopLayer);
    let shown = Receiving::default().scene(commands);
    assert_eq!(layers(&shown.commands), 0);
    std::assert_matches!(shown.commands[0], RenderCommand::PushClipLayer(_));
}

/// An image that was not sent, or whose bytes are not its size's, is
/// drawn as nothing.
#[test]
fn an_image_that_is_not_there_draws_nothing() {
    let messages = Sending::default().picture(scene());
    let Some(FromProgram::Picture { commands }) = messages.last() else {
        panic!("{messages:?}");
    };
    let mut receiving = Receiving::default();
    let FromProgram::Image { id, .. } = messages[0] else {
        panic!("{messages:?}");
    };
    let (format, alpha) = (ImageFormat::Rgba8, ImageAlphaType::Alpha);
    receiving.image(id, format, alpha, (200, 200), vec![0; 16]);
    let shown = receiving.scene(commands.clone());
    std::assert_matches!(
        &shown.commands[2],
        RenderCommand::Fill(FillCommand { brush: anyrender::Paint::Solid(color), .. })
            if *color == Color::TRANSPARENT
    );
}

#[test]
fn a_message_too_long_is_an_error_and_an_end_is_none() {
    let mut long = &u32::MAX.to_le_bytes()[..];
    assert!(read::<ToProgram>(&mut long).is_err());
    assert_eq!(read::<ToProgram>(&mut &[][..]).unwrap(), None);
    let said = ToProgram::Ime(Ime::Preedit("にほん".into(), Some((9, 9))));
    let written = encoded(&said);
    assert_eq!(read(&mut &written[..]).unwrap(), Some(said));
}
