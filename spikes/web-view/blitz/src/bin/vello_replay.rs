//! What replaying another process's draw commands costs where Horizon
//! actually draws: into vello's scene, then on the GPU.
//!
//! The page is loaded in this process and scrolled with wheel events. For
//! each frame, the same document is drawn two ways:
//!
//! - *direct*: `blitz_paint::paint_scene` into a `VelloScenePainter`, as a
//!   document in Horizon's own process is drawn;
//! - *replayed*: recorded into anyrender commands, sent through the same
//!   encoding as the `stream` spike (fonts by id, MessagePack) and back,
//!   then replayed into a `VelloScenePainter`.
//!
//! It times building each vello scene (CPU work on the thread that draws)
//! and compares the two encodings, text included. With `--gpu` it also
//! renders both through `VelloImageRenderer` (wgpu) and compares the
//! pixels, with the direct paint rendered twice as the control; on a
//! machine without a GPU that is a software Vulkan, whose times say
//! nothing of a real GPU.
//!
//! ```text
//! vello_replay [--url URL] [--size WxH] [--scale S] [--frames N] [--gpu] [--out DIR]
//! ```

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyrender::recording::{GlyphRunCommand, RenderCommand, Scene};
use anyrender::ImageRenderer;
use anyrender_vello::{VelloImageRenderer, VelloScenePainter};
use blitz_dom::{Document, DocumentConfig};
use blitz_html::HtmlDocument;
use blitz_net::Provider;
use blitz_traits::events::{
    BlitzWheelDelta, BlitzWheelEvent, BlitzWheelPhase, BlitzWheelSource, PointerCoords, UiEvent,
    UiEventData,
};
use blitz_traits::net::Request;
use blitz_traits::shell::{ColorScheme, Viewport};
use blitz_traits::time::Timestamp;
use peniko::{Blob, FontData};
use serde::{Deserialize, Serialize};
use url::Url;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct FontRef {
    blob: u64,
    index: u32,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
struct NoImage;

type WireCommand = RenderCommand<FontRef, anyrender::Paint, NoImage>;

fn map_font<F, G, B: Clone, I, J>(
    command: &RenderCommand<F, B, I>,
    font: impl FnOnce(&F) -> G,
) -> RenderCommand<G, B, J> {
    match command {
        RenderCommand::PushLayer(c) => RenderCommand::PushLayer(anyrender::recording::LayerCommand {
            fill: c.fill,
            blend: c.blend,
            alpha: c.alpha,
            transform: c.transform,
            clip: c.clip.clone(),
            filter: None,
            backdrop_filter: None,
        }),
        RenderCommand::PushClipLayer(c) => RenderCommand::PushClipLayer(c.clone()),
        RenderCommand::PushMaskLayer(c) => RenderCommand::PushMaskLayer(c.clone()),
        RenderCommand::PopLayer => RenderCommand::PopLayer,
        RenderCommand::Stroke(c) => RenderCommand::Stroke(c.clone()),
        RenderCommand::Fill(c) => RenderCommand::Fill(c.clone()),
        RenderCommand::BoxShadow(c) => RenderCommand::BoxShadow(c.clone()),
        RenderCommand::GlyphRun(c) => RenderCommand::GlyphRun(GlyphRunCommand {
            font_data: font(&c.font_data),
            font_size: c.font_size,
            pixel_snap: c.pixel_snap,
            normalized_coords: c.normalized_coords.clone(),
            embolden: c.embolden,
            style: c.style.clone(),
            brush: c.brush.clone(),
            brush_alpha: c.brush_alpha,
            transform: c.transform,
            glyph_transform: c.glyph_transform,
            glyphs: c.glyphs.clone(),
            anti_aliasing: c.anti_aliasing,
        }),
    }
}

/// Records the document, sends it through the wire form and back.
fn through_the_wire(
    document: &mut blitz_dom::BaseDocument,
    size: (u32, u32),
    fonts: &mut HashMap<FontRef, FontData>,
) -> Scene {
    let mut recorded = Scene::new();
    blitz_paint::paint_scene(&mut recorded, document, 1.0, size.0, size.1, 0, 0);
    let wire: Vec<WireCommand> = recorded
        .commands
        .iter()
        .map(|command| {
            map_font::<_, _, _, anyrender::filters::FilterImage, NoImage>(command, |font: &FontData| {
                let id = FontRef { blob: font.data.id(), index: font.index };
                fonts
                    .entry(id)
                    .or_insert_with(|| FontData::new(Blob::new(Arc::new(font.data.data().to_vec())), font.index));
                id
            })
        })
        .collect();
    let bytes = rmp_serde::to_vec_named(&wire).unwrap();
    let back: Vec<WireCommand> = rmp_serde::from_slice(&bytes).unwrap();
    Scene {
        tolerance: recorded.tolerance,
        commands: back
            .iter()
            .map(|command| {
                map_font::<_, _, _, NoImage, anyrender::filters::FilterImage>(command, |id| {
                    fonts[id].clone()
                })
            })
            .collect(),
    }
}

fn part(values: &[f64], part: f64) -> Option<f64> {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    sorted.get(((sorted.len() as f64 - 1.) * part) as usize).copied()
}

fn summary(values: &[f64]) -> serde_json::Value {
    serde_json::json!({ "median": part(values, 0.5), "p90": part(values, 0.9), "max": part(values, 1.0) })
}

fn main() {
    let mut url = "https://github.com/rail44/horizon/pull/64/files".to_string();
    let mut css = (1280u32, 900u32);
    let mut scale = 1.0f32;
    let mut frames = 30;
    let mut gpu = false;
    let mut out = PathBuf::from("out-vello");
    let mut given = std::env::args().skip(1);
    while let Some(name) = given.next() {
        let mut value = || given.next().unwrap_or_else(|| panic!("{name} takes a value"));
        match name.as_str() {
            "--url" => url = value(),
            "--size" => {
                let size = value();
                let (w, h) = size.split_once('x').unwrap();
                css = (w.parse().unwrap(), h.parse().unwrap());
            }
            "--scale" => scale = value().parse().unwrap(),
            "--frames" => frames = value().parse().unwrap(),
            "--gpu" => gpu = true,
            "--out" => out = PathBuf::from(value()),
            other => panic!("unknown argument {other}"),
        }
    }
    std::fs::create_dir_all(&out).unwrap();
    let size = ((css.0 as f32 * scale) as u32, (css.1 as f32 * scale) as u32);

    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let _entered = runtime.enter();
    let net = Arc::new(Provider::new(None));
    let origin = Instant::now();
    let (final_url, html) = runtime
        .block_on(net.fetch_async(Request::get(Url::parse(&url).unwrap())))
        .expect("the page");
    let html = String::from_utf8_lossy(&html).into_owned();
    let mut document: Box<dyn Document> = Box::new(HtmlDocument::from_markup(
        &html,
        DocumentConfig {
            base_url: Some(final_url),
            net_provider: Some(Arc::clone(&net) as _),
            viewport: Some(Viewport::new(size.0, size.1, scale, ColorScheme::Light)),
            ..Default::default()
        },
    ));
    let mut calm = Instant::now();
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(60) {
        let changed = document.poll(None);
        document.resolve_and_settle(Timestamp::from_duration(origin.elapsed()), None);
        if changed || !net.is_empty() {
            calm = Instant::now();
        }
        if calm.elapsed() >= Duration::from_millis(1500) {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }

    let mut renderer = gpu.then(|| VelloImageRenderer::new(size.0, size.1));
    let mut fonts = HashMap::new();
    let mut direct_ms = Vec::new();
    let mut replay_ms = Vec::new();
    let mut gpu_direct_ms = Vec::new();
    let mut gpu_replay_ms = Vec::new();
    let mut same_encoding = 0;
    let mut same_glyphs = 0;
    let mut glyph_count = Vec::new();
    let mut control_differences = Vec::new();
    let mut pixel_differences = Vec::new();
    let mut encoding_sizes = Vec::new();
    let (x, y) = (css.0 as f32 / 2., css.1 as f32 / 2.);
    for frame in 0..frames {
        if frame > 0 {
            document.handle_ui_event(UiEvent::new(
                UiEventData::Wheel(BlitzWheelEvent {
                    delta: BlitzWheelDelta::Pixels(0., -120.),
                    phase: BlitzWheelPhase::Moved,
                    source: BlitzWheelSource::Wheel,
                    coords: PointerCoords { page_x: x, page_y: y, screen_x: x, screen_y: y, client_x: x, client_y: y },
                    buttons: Default::default(),
                    mods: Default::default(),
                    element: Default::default(),
                }),
                Timestamp::from_duration(origin.elapsed()),
            ));
            document.poll(None);
            document.resolve_and_settle(Timestamp::from_duration(origin.elapsed()), None);
        }

        // Direct: the document painted into vello's scene.
        let mut direct = vello::Scene::new();
        let building = Instant::now();
        blitz_paint::paint_scene(
            &mut VelloScenePainter::new(&mut direct),
            &mut document.inner_mut(),
            1.0,
            size.0,
            size.1,
            0,
            0,
        );
        direct_ms.push(building.elapsed().as_secs_f64() * 1000.);

        // Replayed: what came over the wire, replayed into vello's scene.
        let received = through_the_wire(&mut document.inner_mut(), size, &mut fonts);
        let mut replayed = vello::Scene::new();
        let building = Instant::now();
        received.replay(&mut VelloScenePainter::new(&mut replayed), Default::default());
        replay_ms.push(building.elapsed().as_secs_f64() * 1000.);

        let (a, b) = (direct.encoding(), replayed.encoding());
        encoding_sizes.push((a.path_data.len() + a.draw_data.len(), b.path_data.len() + b.draw_data.len()));
        if a.path_tags == b.path_tags
            && a.path_data == b.path_data
            && a.draw_tags == b.draw_tags
            && a.draw_data == b.draw_data
            && a.transforms == b.transforms
            && a.styles == b.styles
        {
            same_encoding += 1;
        }
        // Text is not in the streams above: vello keeps it as late-bound
        // resources. Fonts are compared by their bytes, since a received
        // font is another blob.
        let (ra, rb) = (&a.resources, &b.resources);
        glyph_count.push(ra.glyphs.len() as f64);
        if format!("{:?}", ra.glyphs) == format!("{:?}", rb.glyphs)
            && ra.normalized_coords == rb.normalized_coords
            && format!("{:?}", ra.color_stops) == format!("{:?}", rb.color_stops)
            && ra.patches.len() == rb.patches.len()
            && ra.glyph_runs.len() == rb.glyph_runs.len()
            && ra.glyph_runs.iter().zip(&rb.glyph_runs).all(|(g, h)| {
                g.font.index == h.font.index
                    && g.font.data.data() == h.font.data.data()
                    && g.transform == h.transform
                    && g.glyph_transform == h.glyph_transform
                    && g.brush_transform == h.brush_transform
                    && g.font_size == h.font_size
                    && format!("{:?}", g.font_embolden) == format!("{:?}", h.font_embolden)
                    && g.hint == h.hint
                    && g.normalized_coords == h.normalized_coords
                    && g.style == h.style
                    && g.glyphs == h.glyphs
            })
        {
            same_glyphs += 1;
        }

        if let Some(renderer) = renderer.as_mut() {
            let mut first = vec![0u8; (size.0 * size.1 * 4) as usize];
            let mut second = first.clone();
            let rendering = Instant::now();
            renderer.render(
                |painter| {
                    blitz_paint::paint_scene(painter, &mut document.inner_mut(), 1.0, size.0, size.1, 0, 0)
                },
                &mut first,
            );
            gpu_direct_ms.push(rendering.elapsed().as_secs_f64() * 1000.);
            // The control: the same direct paint once more.
            let mut again = first.clone();
            renderer.render(
                |painter| {
                    blitz_paint::paint_scene(painter, &mut document.inner_mut(), 1.0, size.0, size.1, 0, 0)
                },
                &mut again,
            );
            control_differences.push(
                first.chunks(4).zip(again.chunks(4)).filter(|(a, b)| a != b).count() as f64,
            );
            let rendering = Instant::now();
            renderer.render(|painter| received.replay(painter, Default::default()), &mut second);
            gpu_replay_ms.push(rendering.elapsed().as_secs_f64() * 1000.);
            let differing = first
                .chunks(4)
                .zip(second.chunks(4))
                .filter(|(a, b)| a != b)
                .count();
            pixel_differences.push(differing as f64);
            if frame == frames - 1 {
                image::RgbaImage::from_raw(size.0, size.1, second)
                    .unwrap()
                    .save(out.join("replayed-gpu.png"))
                    .unwrap();
            }
        }
    }

    let adapter = renderer.as_ref().map(|_| {
        // wgpu does not hand the adapter back through anyrender; name what
        // the environment offers instead.
        std::env::var("VK_ICD_FILENAMES").unwrap_or_else(|_| "system default".into())
    });
    let metrics = serde_json::json!({
        "url": url,
        "css_size": [css.0, css.1],
        "scale": scale,
        "frames": frames,
        "cpu_build_vello_scene_ms": {
            "direct_paint": summary(&direct_ms),
            "replay_received": summary(&replay_ms),
        },
        "identical_vello_encodings": format!("{same_encoding}/{frames}"),
        "identical_glyphs_and_fonts": format!("{same_glyphs}/{frames}"),
        "glyphs_per_frame": summary(&glyph_count),
        "encoding_bytes_first_frame": encoding_sizes.first(),
        "gpu": adapter.map(|adapter| serde_json::json!({
            "vulkan_icd": adapter,
            "render_and_read_back_ms": { "direct": summary(&gpu_direct_ms), "replayed": summary(&gpu_replay_ms) },
            "differing_pixels": summary(&pixel_differences),
            "differing_pixels_direct_twice": summary(&control_differences),
        })),
    });
    let text = serde_json::to_string_pretty(&metrics).unwrap();
    std::fs::write(out.join("metrics.json"), &text).unwrap();
    println!("{text}");
}
