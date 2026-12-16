use anyrender::{AntiAliasing, PaintScene as _};
use peniko::kurbo::{Affine, Rect};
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
