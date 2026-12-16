# Horizon host side today: what exists and what is missing for a region whose pixels come from another process

Read-only study of `/home/user/horizon` on 2026-12-16. Nothing in the repository was changed; no build or test was run.
Facts only; no design is proposed. Statements are cited `path:line`. "inferred" marks what I concluded rather than read.
A line number written with "≈" was read but the exact line was not re-checked.

Abbreviations for dependency paths (all under `~/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/`):

| Short | Directory | Version source |
|---|---|---|
| `blitz-dom/` | `blitz-dom-0.3.0-beta.7/` | Cargo.lock:489-585 |
| `blitz-paint/` | `blitz-paint-0.3.0-beta.7/` | Cargo.lock:489-585 |
| `blitz-shell/` | `blitz-shell-0.3.0-beta.7/` | Cargo.lock:489-585 |
| `anyrender/` | `anyrender-0.16.0/` | Cargo.lock:241-242 |
| `anyrender_vello/` | `anyrender_vello-0.17.0/` | Cargo.lock:267-268 |
| `anyrender_vello_cpu/` | `anyrender_vello_cpu-0.20.0/` | Cargo.lock:286-287 |
| `vello/` | `vello-0.12.1/` | Cargo.lock:7193 |
| `wgpu/`, `wgpu-hal/`, `wgpu-types/` | `-30.0.2/` | Cargo.lock:8052, 8143 |
| `wgpu_context/` | `wgpu_context-0.11.0/` | (registry directory) |

Others: peniko 0.6.1 (Cargo.lock:4709), wasmtime 51.0.1 (Cargo.lock:7479), winit 0.31.0-beta.5 (Cargo.lock:8524).
Root `Cargo.toml` pins Blitz with the `custom-widget` feature (Cargo.toml:87-90, 133) and depends on anyrender / anyrender_vello / vello directly (Cargo.toml:122-126).

---

## 1. The terminal's texture path

### 1.1 What Horizon does

- The terminal screen is a `blitz_dom::Widget`: `impl horizon_ui::blitz_dom::Widget for Screen` (src/terminal/paint.rs:572-724). Its `paint` receives `&mut dyn anyrender::RenderContext`, the computed styles, width, height and scale, and returns an `anyrender::Scene` (src/terminal/paint.rs:573-580).
- It obtains the GPU device by downcasting `context.renderer_specific_context()` to `anyrender_vello::DeviceHandle` (src/terminal/paint.rs:597-598). Without a device it falls back to painting the full vector scene (src/terminal/paint.rs:700-707; docs/terminal-row-texture-design.md:250-255).
- It keeps a `Painted` cache keyed on, among others, the device, and returns a clone of the previous scene when nothing changed (src/terminal/paint.rs:607-625). The texture store is recreated when device or layout changes (src/terminal/paint.rs:688-693) and dropped in `destroy_surfaces` (src/terminal/paint.rs:719-723).
- The store's texture is `Rgba8Unorm` (src/terminal/store.rs:449) with usage `COPY_DST | COPY_SRC` (src/terminal/store.rs:124). It is registered with `context.try_register_custom_resource(Box::new(texture.clone()))` (src/terminal/store.rs:133-135) and released with `unregister_resource` (src/terminal/store.rs:157-159).
- It is referenced from the scene as `Paint::Resource(ImageBrush { image: <ResourceId>, .. })` with a `scene.fill(...)` per strip, using a brush transform from texture slot to screen (src/terminal/store.rs:285-311). Clipping to the strip is done by intersecting rectangles, not by a clip layer (src/terminal/store.rs:298-299).
- The texture's content is produced by Horizon's own second `vello::Renderer`, shared per device (src/terminal/store.rs:393-431), rendering into a scratch texture (`STORAGE_BINDING | COPY_SRC`, src/terminal/store.rs:456-463) with `render_to_texture` (src/terminal/store.rs:338-344), then `copy_texture_to_texture` into the registered texture (src/terminal/store.rs:354-376) and `queue.submit` (src/terminal/store.rs:378). So the widget writes the registered texture itself, on the UI thread, inside `paint`, on the same device as the window renderer (src/terminal/store.rs:1-15).
- Design doc: status implemented (docs/terminal-row-texture-design.md:3). It records that no Blitz/vello layer keeps anything between frames and that `paint_scene` walks the whole document and calls every widget's `paint()` each frame (docs/terminal-row-texture-design.md:32-43); the resource path (45-54); that the store lives and dies with the renderer because wgpu device equality is unreliable across instances (170-174); a remaining cost of about 1.5 ms per frame attributed to "`anyrender_vello`'s copy of every registered texture into Vello's atlas each frame" (340-346); and that an animation anywhere redraws the whole document (352-357).

### 1.2 The `Widget` trait contract (blitz-dom 0.3.0-beta.7)

`trait Widget` (blitz-dom/src/node/custom_widget.rs:75-153):

| Method | Contract | Line |
|---|---|---|
| `connected` / `disconnected` | lifecycle on attach / detach | 79, 81 |
| `attribute_changed` | attribute updates of the host element | 85-87 |
| `can_create_surfaces(&mut dyn RenderContext)` | renderer became active; GPU resources may be created | 94-96 |
| `destroy_surfaces` | renderer suspended; GPU resources must be dropped | 98 |
| `requires_redraw() -> bool` | true makes the document schedule redraws continuously | 102-108 |
| `handle_event(&UiEvent)` | UI events for the element | 110-117 |
| `intrinsic_sizes` | optional intrinsic size | 125-127 |
| `paint(render_ctx, styles, width, height, scale) -> Scene` | returns a scene fragment; doc comment says: get Device/Queue from the context, create your own texture, pass its `ResourceId` in the `Scene` | 129-146 (doc 132-135) |

- Attaching: `BaseDocument::set_custom_widget` (blitz-dom/src/document.rs:1119-1125); `remove_custom_widget` queues `pending_resource_deallocations` (blitz-dom/src/document.rs:1128-1136). A `ProxyRenderContext` records the resource ids a widget registers so they are unregistered with it (blitz-dom/src/node/custom_widget.rs:47-73). Horizon drains pending deallocations in its redraw (src/application.rs:537-539).
- A custom widget replaces the element's tag-specific behaviour (blitz-dom/src/mutator.rs:440-443, 1232-1245). Element payload kinds include `SubDocument`, `CustomWidget`, `Image`, `Canvas(CanvasData)` (blitz-dom/src/node/element.rs:370-394).
- When `paint` is called: `blitz_paint::paint_scene` runs every custom widget's `paint()` ahead of the tree walk, for every custom widget node including those in sub documents, with the note "TODO: Take widget and sub-document visibility into account" (blitz-paint/src/lib.rs:54-61, 82-107). Width/height passed are the final layout size times scale as `u32`; a zero-sized widget is skipped (blitz-paint/src/lib.rs:118-123). `can_create_surfaces` is called on first paint while status is Suspended (blitz-paint/src/lib.rs:135-138); the paint call is at 140-142.
- What `paint` receives: a `RenderContext`, not a `PaintScene`. `RenderContext` has three defaulted methods: `try_register_custom_resource`, `unregister_resource`, `renderer_specific_context` (anyrender/src/lib.rs:100-117). It returns an owned `Scene` that the painter later appends (clone) translated to the element's content-box origin with the element's transform (blitz-paint/src/render.rs:1457-1465).
- `handle_event` is invoked from default-action handling for the target node (blitz-dom/src/events/mod.rs:≈209-240, call at 230), i.e. not when the default was prevented (inferred from the structure of `handle_dom_event`, blitz-dom/src/events/mod.rs:≈135-170).

### 1.3 Redraw when the texture changes without a DOM change

- `requires_redraw()` feeds `BaseDocument::is_animating`, together with `has_canvas` (blitz-dom/src/document.rs:2686-2703).
- Horizon does not rely on that for the terminal. A waker (`Wake`, src/wake.rs:7-22; installed in src/main.rs:144-148; held by the session, src/terminal/session.rs:429, 436) wakes the event loop; `Live::poll` returns `written || woken` (crates/horizon-ui/src/app.rs:229-242, `on_poll` 132-134); blitz-shell's `View::poll` then calls `request_redraw` (blitz-shell/src/window.rs:≈409-419). The terminal pumps frames in `each_layout` (src/terminal/mod.rs:392-393).
- Horizon's own `redraw` (src/application.rs:520-570) calls `horizon_ui::frame`, then `paint_scene` (553-565), and returns `is_animating`. Animation frames are throttled to every Nth refresh (src/application.rs:356-364, 380-406). `src/application.rs` carries copies of blitz-shell's `View::redraw` and `complete_resume` (Cargo.toml:71-86; src/application.rs:449-490).
- A redraw always repaints the whole document (docs/terminal-row-texture-design.md:32-43, 352-357).

### 1.4 What anyrender / anyrender_vello offer for external textures

- `Paint` has `Solid, Gradient, Image, Resource(ImageBrush<ResourceId>), Custom, Pattern` (anyrender/src/types.rs:87-101). `ResourceId` is an opaque id (anyrender/src/resource_id.rs:1-23).
- `VelloWindowRenderer` keeps `texture_handles: FxHashMap<ResourceId, ImageData>` (anyrender_vello/src/window_renderer.rs:169). `try_register_custom_resource` accepts only a boxed `wgpu::Texture` (downcast) and only while the renderer is Active; otherwise it returns `NotActive` / `UnsupportedResourceKind` (198-215). `unregister_resource` at 217-225. `renderer_specific_context` returns a clone of `DeviceHandle` when Active (227-235).
- `DeviceHandle { instance, adapter, device, queue }` (wgpu_context/src/lib.rs:23-29).
- Per frame, `render` builds a `VelloScenePainter` with the renderer, device and texture table (anyrender_vello/src/window_renderer.rs:448-460), **marks every registered texture dirty** (470-472), calls `render_to_texture` (474-488), presents, and `device.poll(wait_indefinitely)` (499-502).
- `suspend` unregisters all textures (anyrender_vello/src/window_renderer.rs:422-430); blitz-shell's `suspend` calls `destroy_surfaces` on the document (blitz-shell/src/window.rs:≈401-407).
- In the scene, `Paint::Resource` resolves to the registered image, or to transparent when the id is unknown (anyrender_vello/src/scene.rs:209-223). `Paint::Custom` becomes transparent (anyrender_vello/src/scene.rs:224).
- `<canvas src="<u64>">` exists in blitz-dom: `CanvasData { custom_paint_source_id: u64 }` (blitz-dom/src/node/element.rs:959-962), parsed by `load_custom_paint_src` (blitz-dom/src/mutator.rs:1532-1541), and `compute_has_canvas` makes such a document animate (blitz-dom/src/document.rs:3139-3146). A grep of blitz-paint 0.3.0-beta.7 found no consumer of `custom_paint_source_id`; inferred: a canvas custom paint source paints nothing in this version.
- `VelloImageRenderer` (offscreen) also lends a device handle and texture table (anyrender_vello/src/image_renderer.rs:22-57, 94-104) and marks textures dirty (106-108). The CPU renderer's `RenderContext` impl is empty (anyrender_vello_cpu/src/scene.rs:333), so it lends no device and registers nothing.

### 1.5 What vello 0.12 requires of the texture

- `Renderer::register_texture` (vello/src/lib.rs:560-601): doc says only textures "rendered with this Renderer", "assumed to have unpremultiplied alpha", and "copied into Vello's image atlas at the start of each frame".
- `override_image` (vello/src/lib.rs:519-549): texture must be `Rgba8Unorm` with `COPY_SRC`; dimensions must match the image it overrides; `mark_override_image_dirty` at 551-558; `unregister_texture` 603-606.
- The engine does `copy_texture_to_texture` from the override into the atlas slot (vello/src/wgpu_engine.rs:486-505; `image_overrides` at 42).
- Atlas size: default 1024, maximum 8192 (vello_encoding-0.12.1/src/image_cache.rs:9-10). Inferred: a registered texture cannot exceed 8192 px on a side, and all images and registered textures of a frame share one atlas.
- Same device: `copy_texture_to_texture` operates within one device (inferred from the wgpu API), and vello's doc restricts to the same Renderer (vello/src/lib.rs:560-601).
- Format consequence (inferred): a BGRA producer (common for IOSurface and many dmabuf formats) cannot be registered directly; the registered texture must be `Rgba8Unorm`.
- Alpha (inferred from the doc at vello/src/lib.rs:560-601): a producer that outputs premultiplied alpha would be composited incorrectly unless opaque.

### 1.6 Textures created elsewhere (dmabuf / IOSurface through wgpu-hal)

- wgpu: `unsafe fn Device::create_texture_from_hal<A>(hal_texture, desc, initial_state)` (wgpu/src/api/device.rs:341-364); safety conditions: created from this device's internal handle, matches `desc`, initialized (332-338). `Device::as_hal` (wgpu/src/api/device.rs:668), `Texture::as_hal` (wgpu/src/api/texture.rs:62).
- Vulkan hal: `texture_from_raw` (wgpu-hal/src/vulkan/device.rs:296); `texture_from_d3d11_shared_handle` (453); `texture_from_dmabuf_fd(fd: OwnedFd, desc, drm_modifier, stride, offset)` (525-532) — "Currently only supports single-plane DMA-bufs" (514), requires feature `VULKAN_EXTERNAL_MEMORY_DMA_BUF` (518-544), Vulkan takes ownership of the fd (520-522). Feature detection in wgpu-hal/src/vulkan/adapter.rs:1054-1066; feature constants `VULKAN_EXTERNAL_MEMORY_FD` and `_DMA_BUF` at wgpu-types/src/features.rs:1230, 1246.
- Metal hal: `texture_from_raw(raw: Retained<ProtocolObject<dyn MTLTexture>>, format, raw_type, array_layers, mip_levels, copy_size, drop_callback)` (wgpu-hal/src/metal/device.rs:415-431). A grep of wgpu-hal's metal backend found no IOSurface-specific function; inferred: the caller must create the `MTLTexture` from the IOSurface itself and hand it in.
- Device features today: `VelloWindowRenderer::build_wgpu_context` requests `options.features | CLEAR_TEXTURE | PIPELINE_CACHE` (anyrender_vello/src/window_renderer.rs:238-242); `wgpu_context` requests `requested & available` (wgpu_context/src/lib.rs:45-47). Horizon constructs the renderer with defaults (`Renderer::new()`, src/application.rs:62, 73). Inferred: the DMA_BUF external-memory feature is not enabled on Horizon's device today; `VelloRendererOptions.features` (anyrender_vello/src/window_renderer.rs:59-96) is the existing knob.
- No code in `src`, `crates`, `agent/src` references dmabuf, IOSurface, `SCM_RIGHTS`, `sendmsg`, `shm_open` or `mmap` apart from the terminald handover (section 5.5) (grep).
- Imported textures would still be subject to 1.5 (Rgba8Unorm, COPY_SRC, per-frame atlas copy) (inferred).

---

## 2. Scene layering

- **One document.** The window has a single `BaseDocument` with html/head/body, and the root view is appended to body (crates/horizon-ui/src/app.rs:57-79). Panes, palette, modals and overlays are all elements of it.
- **Z-order is CSS.** `.pane { position: relative; overflow: hidden; ... }` (src/workspace/mod.rs:186-189); `.pane > .veil` z-index 50 (219); `.lifted` / `.landing` 55 (222, 226); `.tag` 56 (240); `.carried` 200 (257); `.over-workspace { z-index: 100 }` (271). Dialogs: `.dialog-over` is absolute with `z-index: var(--z-modal)`, a dim layer and a surface (crates/horizon-components/src/dialog.rs:9-17). Menus and selects use z-index 60 / 90 (crates/horizon-components/src/menu.rs:42, 53; select.rs:20).
- A sheet over the workspace is a Dialog with `.over-workspace` (src/workspace/over.rs:21-37); an extension's modal is opened as a child of the shell root (src/workspace/over.rs:72-92).
- Blitz's paint tree orders children by stacking context and z-index, hoisting negative z (blitz-dom/src/layout/paint_tree.rs:1-9, 69-83, 180-181; blitz-paint/src/render.rs:1212-1260).
- **Within an element** the draw order is image, svg, custom widget, sub document, input, text, children (blitz-paint/src/render.rs:733-743). So a widget's scene is under the element's own children and under any later-stacked element (inferred from that order plus z-order).
- **Clipping and scrolling.** An element with overflow gets a clip layer, and scroll offset is a transform applied to its content (blitz-paint/src/render.rs:577-590, 715-744). The widget scene is appended inside those layers at the content-box origin with the element transform (blitz-paint/src/render.rs:1457-1465). Inferred: a widget element is clipped and scrolled by its ancestors like any content, because its scene is ordinary vello content in the same scene — it is not a separate surface.
- The widget's `paint()` itself still runs when it is clipped away or invisible (blitz-paint/src/lib.rs:54-61 TODO).
- Known caveat recorded in the manifest: hit testing through clip (Cargo.toml:76-78).
- Because the terminal's texture is a brush fill in the same scene, host UI (veil, tag, palette, dialogs) is drawn above it by normal z-order (inferred from 1.1 and the CSS above; the terminal pane is the existing case).

---

## 3. Events

### 3.1 From winit to the document

- `window_event` in src/application.rs:340-376 handles a few events itself and passes the rest to blitz-shell (`self.inner.window_event`). `RedrawRequested` at 347-368.
- Wheel momentum is synthesized by Horizon (`carry_on`, src/application.rs:639-657, `BlitzWheelDelta::Pixels`, source Momentum); on macOS the system carries scroll (src/application.rs:213-214).
- IME: `InputMethodShell` (src/application.rs:747-814) enables IME with a cursor area and purpose/capabilities.
- Clipboard: paste routing (src/application.rs:179-204, 826-831); primary selection (106-112, 157-174); Wayland MIME handling is Linux-only (704-708).
- `App::dispatch_event` (crates/horizon-ui/src/app.rs:142-197): a paste goes to the focused text taker (143-152); layout is resolved before pointer events (155-168); then Blitz's `EventDriver` (178).
- Dispatch is capture phase then bubble (crates/horizon-ui/src/dispatch.rs:547-599); handlers can `prevent_default`, `stop_propagation`, `capture_pointer` (517-543; `set_pointer_capture` 542).

### 3.2 A built-in view (terminal)

- The terminal element registers `.on("keydown"/"keyup"/"composition")`, `.on_paste`, `.on("pointerdown")`, `.on("wheel")`, `.takes_text(InputPurpose::Terminal, ...)` and `.widget(...)` (src/terminal/mod.rs:355-382). Focus is computed each layout (401-407); copy via `copy(text)` (408-410).
- `src/terminal/input.rs`: `key_down` (30-54: `is_composing`, `is_auto_repeating`, `code`), `composed` (72-86: Preedit / Commit), `pasted` (89-91), `pointer_down` (95-158), `wheel` (162-208: Lines vs Pixels, Momentum source), `drag` (341-376); link-following modifier differs on macOS (405-411).
- Native-only `El` facilities: `takes_text` (crates/horizon-ui/src/el.rs:341-348), `on_paste` (352-355), `widget` (384-390), `copy` / `request_paste` (546-557); IME plumbing in crates/horizon-ui/src/input_method.rs:9-17, 60-90.

### 3.3 An extension's view

What the WIT `events` interface carries (crates/horizon-ui/wit/plugin.wit:152-347):

| Kind | Fields | Line |
|---|---|---|
| `key-event` | named key, character, physical `code`, location, modifiers (u32), `repeat`, `composing`, text | 153-166 |
| `pointer-event` | position, buttons, etc. | 189-209 |
| `wheel-event` | `wheel-delta` = lines or pixels as f64 pairs; phase; source | 211-239 |
| `ime-event` | enabled / preedit / commit / delete-surrounding / disabled | 261-269 |
| `drag-event` | | 274-283 |
| `pasted-image` | | 288-291 |
| `event-data` | key, pointer, input, wheel, scroll, resize, ime, drag, focus, keybinding, paste-image | 294-311 |
| `handled` | `prevent-default`, `stop-propagation`, `asks-page` | 313-319 |

- Exports the host calls: `handle` (322), `command` (336), `after-dispatch` / `after-layout` / `run-effects` (338-342), `tasks: async` (346).
- Document imports relevant here: `listen` (87), `capture-pointer` (91), `focus` (84), `has-focus` (126), `bounds-of` (112), `size` stream (117).
- Host side: the set of event names an extension may listen to is a fixed list (src/plugin_host/document.rs:8-49; includes composition, focus/blur/focusin/focusout, drag*); `listen` (158-174) attaches `El::on` / `on_capture` (src/plugin_host/asks.rs:490-515); payload conversion at src/plugin_host/document.rs:375-495+ (key 410-430, wheel 456-476, ime 493-).
- What does not cross, stated by the guest crate: "What a view cannot have here is what does not cross: a paint widget, the input method for an element that is not a field, pastes of text and the clipboard, the page's selection." (crates/horizon-ui/src/guest.rs:11-14). So an extension gets `ime-event` only through elements that are fields (inferred from that sentence together with the `ime` variant at plugin.wit:261-269), receives pasted images (288-291) but not pasted text, and cannot write the clipboard.

### 3.4 Latency structure

- One wasmtime store per extension, one future, polled from the UI thread (src/plugin_host/mod.rs:9-29; docs/extension-threads-design.md:8-27).
- Each DOM event an extension listens to is a synchronous call: `handle` (src/plugin_host/driving.rs:237-248) → `dispatch` → `self.call(...)` (267-302). `call` polls the plugin's future on the UI thread until answered, parking in 50 ms slices (158-204). After dispatch, `follow` runs after-layout and effects (347-367).
- Limits: 512 MiB memory (src/plugin_host/mod.rs:229), 5 s per call (232), with an epoch watchdog (src/plugin_host/driving.rs:10-33, 499-510). Instantiation uses `run_concurrent` and `call_tasks` (453-597).
- Measured in the design doc: a wake waited a median of 15 ms (docs/extension-threads-design.md:8-27). `#[background]` gives a second instance on its own thread, without a page (31-50). Open points at 126-128.
- The document API is synchronous, everything else async (docs/extension-boundary-design.md:150-159). A non-async export may not wait under WASI 0.3 (docs/standard-interfaces-design.md:184-198).

### 3.5 Key interception by the command model

- The workspace root has `.on_capture("keydown", keys::pressed)` (src/workspace/mod.rs:1434), so it sees keys in the capture phase before any view.
- `src/workspace/keys.rs:16-90`: a modal owns keys (21-23); bound chords and the workspace-mode toggle are prevented and stopped (58-62); in workspace mode no key reaches the view (76-78).
- Default mode key `ctrl+'` (src/workspace/keymap.rs:15); built-in chords (34-45; macOS `meta+c` / `meta+v` 41-44).
- A view declares its keys with `El::keys` → `data-keys` / `data-keys-alone` (crates/horizon-ui/src/keys.rs:1-13, 25-31); WIT `keys` (plugin.wit:617-644) and `data-commands` (329-336).

---

## 4. What an extension can show as pixels, and what the docs decide

### 4.1 Today

- `document.create-element(tag)` is not restricted by tag (src/plugin_host/document.rs:52-62; plugin.wit:52-56, including the SVG namespace). So an extension can build HTML, inline SVG, and `<img>`.
- Images load only from `file://` or base64 `data:` URLs (crates/horizon-ui/src/files.rs:1-10, 21-49). They are decoded per whole URL and never freed (plugins/image/src/view.rs:13-25). `plugins/image` opens png/jpeg/gif/webp/svg and shows them through `guest::modal` (plugins/image/src/lib.rs:14-18).
- No widget, texture or canvas crosses the boundary (crates/horizon-ui/src/guest.rs:11-14; 1.4 for canvas).
- Inferred: the only way an extension can change pixels frame by frame today is replacing an `<img>` data URL, which leaks decoded images (plugins/image/src/view.rs:13-25) and crosses the synchronous document API.

### 4.2 Decided, deferred, and the stated reasons

`docs/extension-boundary-design.md`:
- Decided: extensions are wasm components, not native libraries (27-32); one instance per extension (41-50); the boundary layer is DOM operations (129-136); the host delivers events (146-149); no boundary version (212-225); modal as a resource (346-355); the terminal is built in and its sessions live in terminald (400-409).
- Deferred: "A view that paints itself comes later, through a subset of Canvas 2D if at all." (210-211).
- Deferred: "A view that runs in its own process, and a backend a package brings, wait. Neither core feature needs them now. What was found on the way (wRPC between a wasm view and a native backend, and why it blocks) is in docs/research/plugin-backend-packaging-2026-11-14.md." (410-413). The stated reason is that no core feature needs them now.
- Permits: 463-524 (see 5.2).

`docs/view-runtime-principle.md` (Japanese): status — only `horizon-terminald` is an independent daemon (3-6); principles (10-21); a runtime is split out only when update frequency and survival value both call for it (25-36).

`docs/research/plugin-backend-packaging-2026-11-14.md`: observation only (7). Prototype: wRPC over a Unix socket worked, 1000 calls in 43 ms (198-243, figure at 209); sync and async coexisted (215-219); full path about 1 ms (223-225); polyfilling was removed upstream and versions drift (229-230); in-component wRPC blocked the instance during `block_on` (239-241).

`docs/standard-interfaces-design.md`: proposed, partly built (3-7); `process` exists because "WASI starts no process" (51-52); wasi:http (65-74); access/authority (126-145); WASI 0.3 notes (163-205).

`docs/extension-threads-design.md`: see 3.4.

`docs/preview-pane-design.md`: a previewed extension's view is drawn in the shell's document by the shell's renderer (19-24), under the same 512 MiB / 5 s limits (26-30); a preview pane lends nothing beyond the document — no theme, sessions, or workspace view (32-41). The doc says nothing about self-painting (grep for canvas / paint found nothing).

Today's research notes: `docs/research/web-view-engines-2026-12-16.md` lists Horizon's conditions (15-20), notes a grafting demo that uses `try_register_custom_resource` (80), CEF `OnAcceleratedPaint` dmabuf (103), WPE (114-117), and that a wry child surface cannot have host UI above it (124). `docs/research/web-view-spikes-2026-12-16.md`: spikes under `spikes/web-view/{cef,servo,wpe}` were CPU-only and the GPU handoff is unmeasured (17-27; results 33-43).

---

## 5. Processes and sessions an extension owns; host IPC building blocks

### 5.1 `process`

- WIT (plugin.wit:708-729): resource `process` with `read -> stream<u8>`, `write(stream<u8>)`, `superseded`, `close`; `start(name, command) -> result<process, string>`.
- Host: `src/agent_program.rs:140-175` — `std::process::Command` with stdin and stdout piped (152-153), stderr appended to the agent log (154), `HORIZON_SESSION_ID` removed (155), `HORIZON_SOCKET` set (156-158), pump threads (164-167). Dropping it closes stdin and the program ends (177-178).
- Only two byte pipes. No fd passing, no socket handed over, no shared memory (read of src/agent_program.rs:140-178 and grep, see 1.6).
- The extension's own WASI context has preopened directories and two env vars (src/extension.rs:818-847); the linker adds WASI p3, p2 and wasi-http p3 (src/plugin_host/link.rs:15-22). No socket allowance is configured (grep), and wasmtime-wasi's default address check denies all (wasmtime-wasi-51.0.1/src/sockets/mod.rs:176-180). Inferred: an extension cannot itself open a Unix or TCP socket to its process.
- Inferred: a process started this way could still open its own socket or shared memory outside Horizon's knowledge, since it is unsandboxed (5.2), but the extension (wasm) has no way to reach it and the host has no code for it.

### 5.2 Permissions

- `process.start` requires the host to have been given an agent-program facility and `permitted(accessor, Reach::Start { command })` (src/plugin_host/hosts.rs:264-289).
- Design: fetch/start permits (docs/extension-boundary-design.md:463-524): manifest `access(start = true)` plus the person's permit, stored as `[grants.extension.<name>]` (498-502); "Every extension, every program" (503-505); process.start (509-513); fetch is https only (517-524).
- "The agent started runs as the shell's child, outside any sandbox" (docs/agent-as-extension-design.md:290-291).
- `docs/sandbox-runtime-design.md` concerns the agent's `bash` tool under Fence (1-15, 68-112), not processes an extension starts.

### 5.3 `hosted-sessions`, `jobs`, and how `plugins/agent` outlives its pane

- WIT: `hosted-sessions` (plugin.wit:736-791), `jobs` (795-801), `session-control` (518-536), `agent-program` (657-680).
- A provider instance runs while a call or a handed-out resource is held; the workspace holds a session resource per kept session, so a turn continues after the pane closes (docs/agent-as-extension-design.md:≈26-39); process (91-101); hosted-sessions (102-110); jobs for CLI verbs (117-120).
- `plugins/agent/src/client.rs:214-250`: `process::start`, a `Connection` over the two streams, and a `guest::spawn`ed reader task. `crates/horizon-ui/src/guest/tasks.rs:193-202`: `job` holds a `jobs::Job`.
- Inferred: the process lives exactly as long as the extension instance holds the `process` resource; it does not survive Horizon or an extension reload (src/agent_program.rs:177-178).

### 5.4 Host-to-daemon IPC

- `crates/horizon-wire` (lib doc 1-15): remoc over a Unix socket with tokio. Socket path conventions (socket.rs:23-60: `$HORIZON_TERMINALD_SOCKET`, `$XDG_RUNTIME_DIR/horizon/terminald.sock`, `/tmp/horizon-terminald-$UID.sock`); connect-or-spawn (spawn.rs:1-60); codec `WireCodec = remoc::codec::Postbag` (codec.rs:15); version negotiation `VersionRange` / `ClientHello` (negotiate.rs:17-60); channel caps, with terminal frames as an `rch::watch<TerminalFrame>` snapshot capped at 4 MiB (channels.rs:39-60).
- `TERMINAL_PROTOCOL_VERSION = 22`, equal to the minimum supported (crates/horizon-terminal-core/src/wire.rs:67, 85). A protocol change requires restarting Horizon (AGENTS.md, Building).
- The terminal daemon sends cell-grid frames, not pixels; pixels are produced in the UI process (channels.rs:39-60 with src/terminal/store.rs:338-378).
- `crates/horizon-control` is the CLI control plane, synchronous std I/O over a Unix socket (lib.rs:1-26). `src/terminald.rs:1-40` is the host's client.

### 5.5 fd passing

- The only fd transfer in the tree is terminald's handover to its next image: Linux uses a memfd, other platforms an unlinked temp file (crates/horizon-terminald/src/handover.rs:1-7, 151-165). It is exec-inheritance, not socket passing (inferred from the absence of `SCM_RIGHTS` / `sendmsg` in grep).

---

## 6. Windowless verification

- No window is opened on a person's desktop; Xvfb does not work (.claude/skills/gui-verify/SKILL.md:8-11; AGENTS.md Rules). Document-level tests (13-36); pixels via `anyrender_vello_cpu::VelloCpuImageRenderer` and `blitz_paint::paint_scene` (40-49); real-process tests (65-79); what a person must look at (81-86).
- `horizon_ui::testing::paint` uses the CPU renderer; `paint_with::<R>` / `paint_on` take any `anyrender::ImageRenderer` and call `paint_scene` into a pixel vector (crates/horizon-ui/src/testing.rs:215-254; feature `paint`, crates/horizon-ui/Cargo.toml:11, 40).
- With the CPU renderer a widget gets no device and `Paint::Resource` paints transparent (docs/terminal-row-texture-design.md:259-271; anyrender_vello_cpu/src/scene.rs:333).
- GPU offscreen tests use `paint_with::<VelloImageRenderer>` (tests/terminal.rs:789, 1119, 1141, 1158; tests/workspace.rs:1908); they need a Vulkan device or lavapipe (docs/terminal-row-texture-design.md:273-286) and are outside the `sandboxed` nextest profile (288-290).
- Implications for an element whose content comes from another process (inferred):
  - Under the default CPU test path such an element would be blank unless it has a non-texture fallback, as the terminal has (src/terminal/paint.rs:700-707).
  - `VelloImageRenderer` creates its own `WGPUContext` (anyrender_vello/src/image_renderer.rs:22-57), so a test device differs from any window device; a texture imported for one is not usable on the other (1.5, same device).
  - A test that involves the real producer process falls under the "real-process tests" category and, if GPU, outside the sandboxed profile.

---

## 7. macOS versus Linux

- Backend choice is wgpu's: `Backends::from_env().unwrap_or_default()` (wgpu_context/src/lib.rs:124-133), default = all (wgpu-types/src/backend.rs:140-144); adapter from env or default (wgpu_context/src/lib.rs:39-41). vello enables wgpu's default features (vello Cargo.toml:46-59, 105-112), which include metal, vulkan, gles, dx12 (wgpu Cargo.toml:≈52-58). Inferred: Metal on macOS; Vulkan, or GLES where Vulkan is missing, on Linux. Horizon sets no backend itself (src/application.rs:62, 73).
- Texture import differs per backend: dmabuf import exists only for Vulkan and only single-plane (wgpu-hal/src/vulkan/device.rs:514-544); Metal has only `texture_from_raw` from an `MTLTexture` (wgpu-hal/src/metal/device.rs:415-431). Inferred: on a Linux machine that falls back to GLES there is no import path in wgpu-hal 30 that I found.
- anyrender_vello: Apple-specific composite-alpha handling (anyrender_vello/src/window_renderer.rs:290-299, 351-366); surface format Rgba8Unorm / Bgra8Unorm with `PresentMode::AutoVsync` (368-379); `DEFAULT_THREADS` is 1 on macOS and unset elsewhere (anyrender_vello/src/lib.rs:18-21).
- Horizon's own platform cfgs: macOS carries scroll momentum itself (src/application.rs:213-214); `macos_handler` (432-437); Wayland MIME types on Linux (704-708); link modifier (src/terminal/input.rs:405-411); `meta+c` / `meta+v` (src/workspace/keymap.rs:41-44); also src/main.rs:23, crates/horizon-theme/src/spec.rs:75, program naming in src/agent_program.rs:85-91; handover memfd is Linux-only (crates/horizon-terminald/src/handover.rs:151-165).

---

## Summary tables

### Exists

| Capability | Where |
|---|---|
| Native widget element that registers a wgpu texture and fills with it in the shared scene | src/terminal/paint.rs:572-724; src/terminal/store.rs:124-135, 285-311 |
| Host UI above such an element through CSS z-order in one document | crates/horizon-ui/src/app.rs:57-79; src/workspace/mod.rs:186-271 |
| Ancestor clip and scroll apply to the widget scene | blitz-paint/src/render.rs:577-590, 715-744, 1457-1465 |
| Wake → poll → redraw without a DOM change | src/wake.rs:7-22; crates/horizon-ui/src/app.rs:229-242 |
| Extension starts a native program with a per-program permit; byte streams on stdin/stdout | plugin.wit:708-729; src/plugin_host/hosts.rs:264-289 |
| Resources that keep an extension instance alive beyond a pane | plugin.wit:736-801; docs/agent-as-extension-design.md:≈26-39 |
| Unix-socket RPC with version handshake for the host's own daemons | crates/horizon-wire (negotiate.rs:17-60) |
| wgpu import entry points for foreign textures | wgpu/src/api/device.rs:341-364; wgpu-hal vulkan/device.rs:525-532; metal/device.rs:415-431 |
| Offscreen GPU painting in tests | crates/horizon-ui/src/testing.rs:222-254 |

### Missing

| Gap | Where |
|---|---|
| No widget / texture / canvas across the extension boundary | crates/horizon-ui/src/guest.rs:11-14 |
| Self-painting and out-of-process views deferred | docs/extension-boundary-design.md:210-211, 410-413 |
| No IME for a non-field element, no text paste, no clipboard, no selection for an extension | crates/horizon-ui/src/guest.rs:11-14 |
| Every extension event is a synchronous wasm call on the UI thread | src/plugin_host/driving.rs:158-204, 267-302 |
| `process` has pipes only: no fd passing, socket, or shared memory; extension has no sockets | src/agent_program.rs:152-153; wasmtime-wasi sockets/mod.rs:176-180 |
| Extension-started process is an unsandboxed child that ends when its resource drops | docs/agent-as-extension-design.md:290-291; src/agent_program.rs:177-178 |
| Registered texture must be Rgba8Unorm + COPY_SRC, same renderer, unpremultiplied, copied to an atlas (max 8192) every frame | vello/src/lib.rs:519-601; anyrender_vello/src/window_renderer.rs:470-472 |
| DMA_BUF device feature not requested (inferred) | src/application.rs:62, 73; anyrender_vello/src/window_renderer.rs:238-242 |
| dmabuf import Vulkan-only and single-plane; no IOSurface helper | wgpu-hal vulkan/device.rs:514; metal/device.rs:415-431 |
| CPU test renderer shows registered textures as transparent | docs/terminal-row-texture-design.md:259-271 |
| Widget `paint()` runs every frame regardless of visibility; any redraw repaints the whole document | blitz-paint/src/lib.rs:54-61; docs/terminal-row-texture-design.md:32-43 |
