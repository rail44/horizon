# Application-level precedents for a host/foreign-renderer boundary

Research date: 2026-12-16. Read-only survey; no recommendation is made.

## 0. Method, evidence marks, reach

Evidence marks used on every claim:

- **[V]** read by me in a primary source (source file, in-repo doc); the path or URL follows.
- **[V*]** primary page (GitHub issue/PR/discussion) fetched through a summarising fetch tool. The page is primary, but quotes are as relayed by the tool and were not byte-checked.
- **[S]** secondary source.
- **[M]** from memory, unverified. Not to be treated as fact.

Local source trees (all under `/tmp/claude-0/s/854032300025/scratchpad/`; `BW` = `boundary-work`, `EW` = `engines-work`):

| Tree | Commit / version |
|---|---|
| `BW/flutter` (flutter/flutter, sparse) | cf4ab8433e2b, 2026-12-16 |
| `BW/chromium/*` (single files, raw.githubusercontent.com/chromium/chromium/main) | `main` as of 2026-12-16; file names are the path with `/` replaced by `_` |
| `BW/electron` (sparse) | fb5aa93de0f7, 2026-12-16 |
| `EW/cef` | 0b90c4d83ffa, 2026-12-15 |
| `EW/obs-browser` | 08a0ada1d77b, 2026-11-17 |
| `EW/bevy_cef`, `EW/wef`, `EW/wry` | as cloned by an earlier task (commit not re-read) |
| `wpe/wpewebkit-2.54.5` | release tarball 2.54.5 |
| `BW/webkit-gtk` (WebKit/WebKit, sparse) | c10bf4920674, 2026-12-16 |
| `BW/gtk` (present in the directory, cloned by another task) | 446a00edfebe, 2026-12-16 |
| `BW/qtwebengine`, `BW/qtwayland` (sparse) | 40c2b6ebb5b5 / fedaa3aabea9 |
| `BW/neovim`, `BW/kitty`, `BW/vscode-docs`, `BW/zed` (sparse) | 4c64232b5368 / 5c8d58c3e9c8 / 09ebe21f6cdb / 329ef4875474 |
| `BW/slint` (present, cloned by another task) | 446fcaf3c87a |
| `BW/misc/*` | single raw files: AOSP `SurfaceControlViewHost.java`, jupyter_client `messaging.rst`, ipywidgets `messages.md`, servo `webview.rs` + `rendering_context.rs`, Verso and tauri-runtime-verso READMEs, Firefox `gfx/docs/RenderingOverview.md`, libcosmic `applet/mod.rs` |

Not reachable / not attempted: Chromium design docs on Google Docs (surface synchronisation, InputVizard, inner WebContents, MPArch), docs.flutter.dev, api.flutter.dev, doc.qt.io, developer.android.com, developer.apple.com, Unreal Engine source (private), Unity docs, gitlab.gnome.org (GTK was read from a GitHub-side clone already present), the GitHub REST API for repositories outside this session (issues were read via page fetch instead).

---

## 1. Flutter: external textures vs platform views

Flutter is the closest structural analogue to the host described in the task: the whole UI is one GPU-rendered scene, and the framework had to decide four separate times how a foreign view enters it.

### 1.1 External texture (`Texture` widget)

- (a) **What crosses:** a GPU texture (or pixel buffer), referenced from the scene by an integer id from a platform texture registry. "A texture widget refers to its backend texture using an integer ID." [V] `BW/flutter/packages/flutter/lib/src/widgets/texture.dart`.
  - Linux: the plugin subclasses `FlTextureGL` and returns a GL texture name/target/size from a `populate` callback, called on the raster side; "Flutter only accepts textures in GL_RGBA8 format". There is also `FlPixelBufferTexture` (CPU pixels). [V] `BW/flutter/engine/src/flutter/shell/platform/linux/public/flutter_linux/fl_texture_gl.h`, `fl_pixel_buffer_texture.h`.
  - macOS: the texture object supplies a `CVPixelBuffer` via `copyPixelBuffer`. [V] `.../darwin/macos/framework/Source/FlutterExternalTexture.mm:39`.
- (b) **Who composites:** Flutter. The texture is an ordinary scene node; anything can be drawn above it. [V] texture.dart ("A rectangle upon which a backend texture is mapped").
- (c) **Input/IME/a11y:** nothing. The Texture widget carries pixels only; the docs describe no input path. [V] texture.dart (absence). Everything else is the plugin's business.
- (d) **Sizing/sync:** "The size of the rectangle is determined by its parent widget, and the texture is automatically scaled to fit." Textures are "repainted autonomously as dictated by the backend ... generally does not involve executing Dart code." There is a `freeze` flag. No resize handshake exists: a size mismatch is shown stretched. [V] texture.dart.
- (e) **Lifetime:** ids come from the registry; "The use of texture IDs currently unknown to the registry will silently result in a blank rectangle." [V] texture.dart.

### 1.2 Android platform views: four modes, each a redesign of the previous

Source for all of this subsection: [V] `BW/flutter/docs/platforms/android/Android-Platform-Views.md`, `Virtual-Display.md`, `Texture-Layer-Hybrid-Composition.md`, `BW/flutter/docs/platforms/Hybrid-Composition.md`.

| Mode | What crosses for display | Who composites | Documented cost |
|---|---|---|---|
| **Virtual Display (VD)** | the native view renders into a `VirtualDisplay` whose output surface backs a Flutter `Texture` | Flutter | "integrates well into the Flutter drawing system" but "a long tail of issues" in touch, text input and accessibility |
| **Hybrid Composition (HC)** | nothing is redirected: the native `View` is in the real view hierarchy; "The Flutter widget tree is divided into two different Android `View`s, one below the platform view and one above it" | the OS toolkit | "To avoid tearing ... Flutter's composition must be done on the platform thread rather than a dedicated thread"; pre-Android-10 "GPU->CPU->GPU round trip" per frame |
| **Texture Layer HC (TLHC)** | the view sits in the hierarchy at the right place (so native input/a11y work) but its `draw` is redirected to a canvas backing a Flutter `Texture` | Flutter | breaks for `SurfaceView` content ("drawn at the wrong location and/or z-index"), `TextureView`s "do not always show updates correctly"; "originally intended to replace both ... turned out to have some limitations" |
| **HCPP** (opt-in) | native surface composited separately, with transaction sync; needs API 34, Impeller, Vulkan | the OS (SurfaceControl) | no `BackdropFilter`/`ImageFilter` over the view, overscroll stretch not applied, a transparent-view stacking case broken, OS text magnifier cannot see Flutter content behind |

Virtual Display's documented failure modes are the most detailed account I found of what a "pixels into texture" boundary leaves unsolved when the foreign content is a toolkit view [V] `Virtual-Display.md`:

- **Touch:** events hit Flutter's surface, not the foreign view. Workaround: Flutter hit-tests, then synthesises a new `MotionEvent` with translated coordinates. Limitations: "In cases where the View spawns other Views this dispatch may be sent to the wrong place"; "It's possible that there's data being lost" in synthesis.
- **Text input / IME:** the foreign view is in a display "always reported as being unfocused"; "`InputConnections` ... to unfocused Views are normally discarded." Workaround: Flutter's own view proxies the input connection (`checkInputConnectionProxy`), and a `Context` subclass returns Flutter's `InputMethodManager`. "In general this depends on internal Android behavior and is brittle. The Q workaround was a surprise for us as we were broken by what was supposed to be an internal Android refactoring." "Some text functionality is still broken. For example the 'Copy' and 'Share' dialogue is currently not usable."
- **Accessibility:** re-parenting the foreign a11y tree failed; workaround is a **mirror copy** of the foreign nodes built with reflection / parsing serialized nodes: "extremely fragile". Only views that already expose a virtual hierarchy (e.g. WebView) can be mirrored.

Hybrid Composition's general limitations [V] `Hybrid-Composition.md`: "requiring synchronization between OS rendering and Flutter rendering to avoid tearing"; "Coordinating gesture resolution between Flutter's gesture arena and the native gesture system sometimes results in unexpected behaviors". "On iOS and macOS, it is the only mode used for displaying platform views."

Gesture routing in the widget API [V] `BW/flutter/packages/flutter/lib/src/widgets/platform_view.dart`: the platform view "participates in Flutter's gesture arenas, and dispatches touch events to the platform view iff it won the arena." Lifetime is tied to the widget `State`; "Construction of AppKitViews is done asynchronously, before the underlying NSView is ready this widget paints nothing while maintaining the same layout constraints." `UiKitView`: "Clipping operations on a UiKitView can result slow performance" and non-rect clips are approximated.

### 1.3 The embedder-level contract (desktop)

- The embedder API exposes hybrid composition generically: the engine splits the scene into `FlutterLayer`s, each either a backing store Flutter rendered (`kFlutterLayerContentTypeBackingStore`) or a platform view "determined by the embedder"; the embedder gets the ordered list in `present_layers_callback` and composites. Mutations (opacity, clip rect, clip rounded rect, transform) are *passed to the embedder to apply*, because "these transformations cannot be affected by the Flutter compositor because it does not render platform views." [V] `BW/flutter/engine/src/flutter/shell/platform/embedder/embedder.h` (struct `FlutterPlatformView`, `FlutterLayer`, `FlutterCompositor`).
- macOS implements this (`FlutterMutatorView`, `FlutterPlatformViewController`), and needs a dedicated `FlutterCursorCoordinator` "responsible for coordinating cursor changes between platform views and overlays of single FlutterView." [V] `.../darwin/macos/framework/Source/FlutterMutatorView.h`.
- Linux: the GTK embedder's public headers contain textures (`fl_texture*.h`) and no platform-view API; the only "platform view" mentions under `shell/platform/linux` are in `fl_compositor_{opengl,software}.cc`. [V] directory listing of `BW/flutter/engine/src/flutter/shell/platform/linux`. I did not read how `fl_compositor_*` treats a platform-view layer.

### 1.4 What Flutter's history shows

Four Android modes exist concurrently because none dominates [V]: texture-redirect modes (VD, TLHC) keep Flutter's compositing semantics (filters, clips, z-order) and lose native input/IME/a11y correctness or break on content that bypasses the redirect; system-composited modes (HC, HCPP) keep native behaviour and lose scene effects, need the host scene split in two, and need cross-compositor frame sync.

---

## 2. Chromium (viz, OOPIF, guest views) and Electron

### 2.1 viz surface embedding

- (a) **What crosses:** neither pixels nor a texture the embedder samples. Each client submits a `CompositorFrame` (render passes of draw quads plus GPU resource references) to a `CompositorFrameSink` in a separate display-compositor service: "A CompositorFrame contains the complete output meant for display. Each time a client has a graphical update, and receives an OnBeginFrame, it is responsible for creating a CompositorFrame to update its portion of the screen." [V] `BW/chromium/services_viz_public_mojom_compositing_compositor_frame_sink.mojom`. The embedder references the child by id: a `SurfaceDrawQuad` holding a `SurfaceRange` (start = optional fallback surface, end = wanted surface), `default_background_color`, `stretch_content_to_fill_bounds`, and `allow_merge` ("allows this surface to be merged into the embedding surface, avoiding an intermediate texture"). [V] `components_viz_common_quads_surface_draw_quad.h`, `components_viz_common_surfaces_surface_range.h`.
- (b) **Who composites:** the display compositor, which "uses Gpu or software to composite a set of frames, from multiple clients, into a single backing store". [V] `components_viz_README.md`. Since the embedder's own quads and the child's are aggregated into one list, embedder content above the child is ordinary quad ordering ([M] for the ordering detail; [V] for aggregation into a single backing store).
- (d) **Sizing and synchronisation: this is the most explicit handshake of any precedent.**
  - `SurfaceId = FrameSinkId + LocalSurfaceId`. `LocalSurfaceId` has a `parent_sequence_number` "incremented by the embedder of the client", a `child_sequence_number` "incremented by the client itself", and an `embed_token` "to make SurfaceIds unguessable ... clients might exploit this fact to embed surfaces they're not allowed to." A new id is allocated "because of some change in its state (e.g. size, device scale factor, etc.)". [V] `components_viz_common_surfaces_local_surface_id.h`.
  - The embedder's frame lists `activation_dependencies`: "the set of dependent SurfaceIds that should be active in the display compositor before this CompositorFrame can be activated", bounded by a `deadline`: "Once this deadline passes, this CompositorFrame should be forcibly activated." The deadline is counted in frames. [V] `compositor_frame_metadata.h`, `frame_deadline.h` (fetched from chromium `main`).
  - Net effect: on resize the embedder allocates a new id for the child, and its own new frame is held back until the child has produced a matching frame or a bounded number of frames passes; meanwhile the fallback surface (optionally stretched) or the background colour is shown. [V] for each mechanism; the combined description is my reading.
  - Back-pressure: `DidReceiveCompositorFrameAck` "provides backpressure from the display compositor so that frames are submitted only at the rate it can handle them"; `OnBeginFrame` drives production and "If the client is unresponsive then begin frames will be throttled and eventually stopped entirely"; resources are handed back through `ReclaimResources` / ack. [V] `compositor_frame_sink.mojom`.
- (e) **Lifetime:** `referenced_surfaces` keeps child surfaces alive; `OnSurfaceEvicted` tells a client to stop submitting to an id. [V] same files.
- (c) **Hit testing:** the frame submission itself carries a `HitTestRegionList`, so the compositor side can resolve a point to a client. [V] `compositor_frame_sink.mojom` (`SubmitCompositorFrame(..., HitTestRegionList? hit_test_region_list, ...)`), `components_viz_README.md` ("service/hit_test: Service-side code to resolve input events to individual clients").

### 2.2 Out-of-process iframes: input, IME, focus, a11y, crash

- **Structure:** a child frame in another process has a `RenderWidgetHostViewChildFrame`, which "is not a platform-specific class; rather, the embedding renderer process implements the platform containing the widget, and the top-level frame's RenderWidgetHostView will ultimately manage all native widget interaction." `CrossProcessFrameConnector` bridges to the proxy in the parent's process, carrying "information necessary for compositing child frame textures, and also can pass platform messages such as view resizing." [V] `content_browser_renderer_host_render_widget_host_view_child_frame.h`, `..._cross_process_frame_connector.h`.
- **Pointer:** a browser-side router "maintains a mapping of RenderWidgetHostViews to Surface IDs that they own. When an input event requires routing based on window coordinates, this class requests a Surface hit test from the provided |root_view| and forwards the event to the owning RWHV". The router's own comments list the state it must carry across the boundary: mouse capture between down and up, a wheel target for the duration of a scroll, a touch target per sequence, scroll **bubbling** from child to ancestor (and its cancellation when a view dies), synthesised MouseEnter/Leave for *multiple* processes, and an extra mouse-up to the main frame "to clear any cached mouse state". [V] `components_input_render_widget_host_input_event_router.h`.
- **IME:** one `TextInputManager` per tab "receives updates of TextInputState from multiple sources and decides what the new TextInputState is"; "The tab's top-level RWHV should be an observer of TextInputManager to get notifications about changes in TextInputState or other IME related state for child frames." State tracked per view: text input state, selection region/caret bounds, composition range with per-character bounds, selected text with surrounding context, and password masking. [V] `content_browser_renderer_host_text_input_manager.h`. So the single native widget stays the only OS IME client; child frames only report state up.
- **Keyboard focus:** keyboard events go to the focused frame's widget; `WebContentsImpl` tracks a focused frame tree and focused WebContents for nested cases. [V] for the existence of that tracking (`content_browser_web_contents_web_contents_impl.h` comments at 352-359, 1525-1532); the routing rule itself is [M].
- **Accessibility:** "Chromium builds a separate independent accessibility tree for each frame. Each frame gets its own tree ID, and it keeps track of the tree ID of its parent frame (if any) and any child frames. In Chrome's main browser process ... Chromium dynamically composes all of the frames into a single virtual accessibility tree on the fly". [V] `docs_accessibility_overview.md`.
- **Crash:** the connector carries crash-visibility bookkeeping (histograms for a crashed child frame that is or becomes visible). [V] `cross_process_frame_connector.h`. The "sad frame" placeholder UI is [M].
- Cursor shape, clipboard and drag-and-drop for OOPIFs: not read; [M] they are browser-process services reached by each renderer over IPC, with the root view applying the cursor.

### 2.3 `<webview>` / guest views

- "Guest View is a mechanism for embedding a page inside another page. Unlike iframes, the embedded content has a distinct FrameTree." It is "currently implemented using inner WebContents", with "an effort to migrate Guest Views to use MPArch". [V] `components_guest_view_README.md`. For accessibility, `<webview>` "is handled the same as frames". [V] `docs_accessibility_overview.md`.
- The earlier `<webview>` implementation (BrowserPlugin, with its own compositing and input forwarding path) and the reasons it was replaced by the OOPIF machinery: [M]; the design docs are on Google Docs and were not reachable.
- A large part of the guest-view layer is *policy* crossing the boundary rather than pixels: the embedder is consulted for permission requests, new windows, dialogs. [V] `extensions_browser_guest_view_web_view_README.md`.

### 2.4 Electron

- **WebContentsView:** a `View` that displays a WebContents inside a `BaseWindow`; bounds set with `setBounds`; z-order is child order ("If the same View is added to a parent which already contains it, it will be reordered such that it becomes the topmost view"). [V] `BW/electron/docs/api/web-contents-view.md`, `view.md`. These are views inside one Chromium, i.e. the viz mechanism above; whether a WebContentsView is a separate native child window on any platform is [M] (not read).
- **Offscreen rendering:** "lets you obtain the content of a `BrowserWindow` in a bitmap or a shared GPU texture, so it can be rendered anywhere"; "uses a similar approach to that of the Chromium Embedded Framework". Modes: GPU shared texture (`webPreferences.offscreen.useSharedTexture`, marked *Experimental*), GPU with CPU shared-memory bitmap (default; "frame has to be copied from the GPU to the CPU"), and software output device. [V] `BW/electron/docs/tutorial/offscreen-rendering.md`, `docs/api/structures/web-preferences.md`.
- **Shared texture payload:** `ntHandle` (Windows), `ioSurface` (macOS), `nativePixmap` with per-plane `fd`/`stride`/`offset`/`size` and a `modifier` (Linux dmabuf), plus `codedSize`, `visibleRect`, `contentRect` (dirty), `colorSpace`, `pixelFormat`, `timestamp`, `frameCount` ("May contain gaps if frames are dropped"), and `widgetType` "`popup` or `frame`". [V] `docs/api/structures/offscreen-shared-texture.md`, `shared-texture-handle.md`.
- **How the frame is produced:** not from the compositor's output directly but through the frame-sink *video capturer*: a `CopyOutputRequest` copies each damaged frame into a GPU-memory-buffer pool of capacity 10; the texture "cannot be directly passed to another process" by the user, must be `release()`d promptly ("Do not keep it for long, or it will drain the buffer pool"). [V] `BW/electron/shell/browser/osr/README.md`. So this path is a per-frame GPU copy and is rate-limited by a capture oracle, not vsync-locked to the consumer.
- **Input:** `contents.sendInputEvent(inputEvent)`; cursor via the `cursor-changed` event; `invalidate()`, `setFrameRate()`, `startPainting()`. [V] headings in `docs/api/web-contents.md`. IME composition for offscreen windows: no API found in the headings I listed; not established either way.

---

## 3. CEF off-screen rendering and its consumers

### 3.1 The contract CEF exposes

All [V] from `EW/cef/include/cef_render_handler.h` and `cef_browser.h` unless marked.

- (a) **Display:** two alternatives selected at creation. `OnPaint`: a CPU BGRA buffer of the whole view plus dirty rects ("only called when CefWindowInfo::shared_texture_enabled is set to false"). `OnAcceleratedPaint`: a shared handle: "on Windows it is a HANDLE to a texture that can be opened with D3D11 OpenSharedResource1 or D3D12 OpenSharedHandle, on macOS it is an IOSurface pointer ..., and on Linux it contains several planes, each with an fd to the underlying system native buffer."
- **Buffer lifetime rule:** "The underlying implementation uses a pool to deliver frames. As a result, the handle may differ every frame ... The handle's resource cannot be cached and cannot be accessed outside of this callback. It should be reopened each time this callback is executed and the contents should be copied to a texture owned by the client application."
- **Popups are a second surface:** both paint callbacks carry a `type` "the view or the popup widget"; `OnPopupShow` / `OnPopupSize` give the popup's rect "in view coordinates". A `<select>` dropdown is therefore something the embedder must composite itself.
- (b) **Compositing:** the embedder; CEF only produces the frame.
- (c) **Input, all pushed by the embedder:** `SendKeyEvent` (deprecated in favour of `SendKeyboardEvent`), mouse click/move/wheel, touch, `SetFocus` ("Set whether the browser is focused"), `SendCaptureLostEvent`.
  - **IME** is a five-call contract plus two callbacks: embedder calls `ImeSetComposition`, `ImeCommitText`, `ImeFinishComposingText`, `ImeCancelComposition`; CEF calls back `OnImeCompositionRangeChanged` with "the bounds of each UTF-16 code unit in view coordinates" (for candidate window placement) and `OnTextSelectionChanged`. The doc ties completion to the *host toolkit's* IME events: "a WM_IME_COMPOSITION message ... (on Windows), or ... a 'commit' signal of GtkIMContext (on Linux), or insertText of NSTextInput (on Mac)". Also `OnVirtualKeyboardRequested`.
  - **Cursor:** `CefDisplayHandler::OnCursorChange`. [V] `cef_display_handler.h:151`.
  - **Drag and drop:** outbound drags start with `StartDragging` (embedder runs the OS drag, then calls `DragSourceEndedAt` / `DragSourceSystemDragEnded`); inbound drags are fed by `DragTargetDragEnter/Over/Leave/Drop`; `UpdateDragCursor`.
  - **Accessibility:** for windowless browsers "the full tree is computed, and events are passed to CefAccessibiltyHandler, but platform accessibility objects are not created. The client may implement platform accessibility objects using CefAccessibiltyHandler callbacks if desired."
  - **Geometry is pulled:** CEF calls `GetViewRect`, `GetScreenPoint`, `GetScreenInfo` (device scale factor), `GetRootScreenRect`.
- (d) **Resize:** `WasResized`: "The browser will first call CefRenderHandler::GetViewRect to get the new size and then call CefRenderHandler::OnPaint asynchronously with the updated regions." There is **no acknowledgement** that pairs a host frame with a browser frame of the new size; the frame simply arrives later with its own dimensions. Frame pacing is either `windowless_frame_rate` (default 30) or host-driven `SendExternalBeginFrame` ("Only valid when CefWindowInfo::external_begin_frame_enabled is set to true"). `WasHidden` stops painting.
- (e) **Crash:** `CefRequestHandler::OnRenderProcessTerminated`. [V] `cef_request_handler.h:270`.

### 3.2 OBS browser source (obs-browser)

All [V] from `EW/obs-browser/obs-browser-source.cpp`, `browser-client.cpp`, `browser-client.hpp`.

- Creates a windowless browser with `shared_texture_enabled = hwaccel` and, when no custom fps is set, `external_begin_frame_enabled = true` with `windowless_frame_rate = 0`, then calls `SendExternalBeginFrame()` from its own render tick, i.e. OBS's renderer clocks the browser.
- Imports the handle per platform: `gs_texture_create_from_iosurface` (macOS), `gs_texture_open_nt_shared` (Windows), `gs_texture_create_from_dmabuf` with format/modifier handling (Linux), destroying and recreating its texture object on each accelerated paint.
- **Popups are not composited:** every paint path returns early on `type != PET_VIEW`, with the comment `// TODO Overlay texture on top of bs->texture`.
- **Input is partial:** mouse click/move/wheel, `SetFocus`, `SendKeyEvent` are forwarded (the "Interact" window). A grep of the plugin finds no `Ime*` calls, no `OnCursorChange`, no `StartDragging`, no `OnPopupShow` handler. OBS is a video-source consumer; it shows how little of the contract is needed for display and how much is left when interaction matters.
- Resize: `WasResized()` then frames arrive at the new size; crash: `OnRenderProcessTerminated` handler present.

### 3.3 Game-engine style integrations

- `bevy_cef` (Bevy): `shared_texture_enabled: true`, retains the latest IOSurface from `on_accelerated_paint` on macOS; has a separate **popup** texture slot; implements IME via `ime_set_composition` driven by the windowing layer's IME events, and notes a workaround for IME enablement in the windowing crate. [V] `EW/bevy_cef/crates/bevy_cef_core/src/browser_process/browsers.rs`, `renderer_handler.rs`, `EW/bevy_cef/src/keyboard.rs`.
- `wef`: wraps popup show/size, cursor change, IME composition-range callbacks and drag start through a C++ shim. [V] file-level grep of `EW/wef/crates/wef/cpp/*`, `src/browser_handler.rs` (not read line by line).
- CEF's own reference OSR client carries separate per-platform files for IME (`osr_ime_handler_win.cc`), drag-and-drop (`osr_dragdrop_win.cc`), accessibility (`osr_accessibility_node_win.cc`), touchpad, and a GTK OSR window with IME callbacks. [V] listing of `EW/cef/tests/cefclient/browser/`. The amount of per-platform code in the *reference* consumer is itself evidence of what the texture boundary leaves to the embedder.
- Unreal Engine's web browser widget and Unity embedded-browser assets using CEF OSR: [M], sources not reachable.

---

## 4. WebKitGTK, GTK4, WPE

### 4.1 Web process to UI process (both ports)

- (a) **What crosses:** buffer handles, created once and then referenced by id. Messages to the UI process: `DidCreateDMABufBuffer(id, DMABufBufferAttributes, usage)`, `DidCreateSHMBuffer(id, ShareableBitmapHandle)`, `DidCreateAndroidBuffer`, `DidDestroyBuffer(id)`, `Frame(id, damage rects, syncFD)`, `DidChangeBufferConfiguration(bufferCount)`. Messages back to the web process: `FrameDone()` and `ReleaseBuffer(id, releaseFence)`. [V] `wpe/wpewebkit-2.54.5/Source/WebKit/UIProcess/glib/AcceleratedBackingStore.messages.in`, `.../WebProcess/WebPage/CoordinatedGraphics/AcceleratedSurface.messages.in`.
- So the shape is a small swap chain over IPC: explicit buffer registration, per-frame "show buffer N with this damage and this sync fence", an explicit frame-done back-pressure signal, and an explicit release with a release fence. [V] same files.

### 4.2 WebKitGTK into the GTK4 scene

- The UI process wraps the dmabuf in a `GdkDmabufTexture` (`gdk_dmabuf_texture_builder_*`, with `set_update_texture` / `set_update_region` for damage) and draws it with `gtk_snapshot_append_texture`; alternatives are an EGLImage bound to a `GdkGLTexture`, and a cairo surface for SHM. [V] `BW/webkit-gtk/Source/WebKit/UIProcess/gtk/AcceleratedBackingStore.cpp` (lines 290-303, 377-423, 514-520).
- (b) The texture is a normal GSK render node, so GTK composites and other widgets can be above it. [V] for the snapshot call; consequence is standard GTK behaviour [M].
- The buffer is drawn at its own size divided by the device scale factor, not stretched to the widget. [V] same file, lines 290-295.
- WebKit does not use `GtkGraphicsOffload`: no occurrence under `Source/WebKit/UIProcess`. [V] grep.
- `GtkGraphicsOffload` (4.14+) "Bypasses gsk rendering by passing the content of its child directly to the compositor" (a Wayland subsurface path), and its documented exclusions are exactly the costs of a system-composited boundary: "only works on Linux with Wayland"; prohibited by "Clipping, such as rounded corners", "Translucent video content", "Transforms that are more complex than translations and scales", "Filters such as opacity"; "most efficient if there are no controls drawn on top"; GTK "will automatically fall back to normal rendering". [V] `BW/gtk/gtk/gtkgraphicsoffload.c`.
- Input, IME, clipboard, DnD and a11y in WebKitGTK are handled by the `WebKitWebView` GTK widget in the UI process and forwarded over WebKit's own IPC: [M] (the widget sources were cloned but not read).

### 4.3 WPEPlatform embedder contract

All [V] from `wpe/wpewebkit-2.54.5/Source/WebKit/WPEPlatform/wpe/` (headers and `WPEView.cpp`) and `Source/WebKit/UIProcess/wpe/AcceleratedBackingStore.cpp`.

- (a) `WPEBuffer` subclasses: `WPEBufferDMABuf` (fds, strides, offsets, format, modifier), `WPEBufferSHM`, `WPEBufferAndroid`; a buffer can also be imported (`wpe_buffer_import_to_egl_image`, `wpe_buffer_import_to_pixels`) and carries rendering and release **fences**.
- (b) The platform implementation composites: `WPEViewClass::render_buffer(view, buffer, damage rects)` is a virtual the platform implements.
- (d) **Handshake:** "If this function returns TRUE you must call wpe_view_buffer_rendered() when the buffer is rendered and wpe_view_buffer_released() when it's no longer used by the view." WebKit sends `FrameDone` to the web process on `buffer-rendered` and `ReleaseBuffer` on `buffer-released`; it waits for the rendering fence before calling `render_buffer`. The platform announces formats (`get_preferred_buffer_formats`) and size/scale changes (`wpe_view_resized`, scale, screen, toplevel state). No resize acknowledgement pairing was found in the view API; `set_opaque_rectangles` is a hint.
- (c) **Input** is pushed in by the platform as `WPEEvent`s through `wpe_view_event` (pointer down/up/move/enter/leave, scroll, key down/up, touch down/up/move/cancel), plus `wpe_view_focus_in/out`. Cursor: `set_cursor_from_name` / `set_cursor_from_bytes` virtuals. Pointer lock virtuals. Clipboard: `WPEClipboard` object with formats/content/read. Accessibility: `get_accessible` virtual returning a `WPEViewAccessible`, with an ATK bridge directory. No drag-and-drop header exists in the directory.
- **IME:** `WPEInputMethodContext` is an object the platform subclasses, with virtuals `get_preedit_string`, `filter_key_event`, `focus_in`, `focus_out`, `set_cursor_area`, `set_surrounding`, `reset`, signals `preedit-started`, `preedit-changed`, `preedit-finished`, `committed`, `delete-surrounding`, and input purpose/hints. This is the same vocabulary as GtkIMContext and Wayland text-input.
- `EW/wpe-platform-gtk` is an existing WPEPlatform implementation that hosts a WPE view in a GTK app (not read in this task).

---

## 5. Qt

### 5.1 Qt WebEngine into the Qt Quick scene graph

- (a) Chromium's display compositor output is intercepted: `Compositor` is "Used by quick/widgets libraries for accessing the frames and controlling frame swapping", is identified by an id that "Maps to viz::FrameSinkId internally", and exposes `texture(QQuickWindow*, ...)` returning a `QSGTexture`, plus `size()`, `devicePixelRatio()`, `requiresAlphaChannel()`, `textureIsFlipped()`, `waitForTexture()` ("Wait on texture to be ready aka. sync"), `releaseTexture()`. [V] `BW/qtwebengine/src/core/compositor/compositor.h`.
- The native path imports the front buffer per platform: dmabuf native pixmap (EGL, or via an X pixmap under GLX: "GLX: Importing multiple planes is not supported"), `IOSurface` on macOS, `VkImage`, D3D11. [V] `BW/qtwebengine/src/core/compositor/native_skia_output_device_opengl.cpp` and sibling file names. A software output surface exists as well. [V] file listing.
- (d) **Swap handshake:** the compositor calls the observer's `readyToSwap()` ("There's a new frame ready, time to swapFrame()"), and the scene-graph side calls `swapFrame()` ("Update to next frame if possible"). Only one observer per compositor. Creation "happens on a different thread in the depths of viz", which is why the id exists before the object. [V] `compositor.h`.
- (b) Qt Quick composites the texture as a scene-graph node; QML items can be above. [M] for the consequence.
- (c) Input, IME, cursor, a11y: handled by the Qt item acting as Chromium's RenderWidgetHostView delegate (`render_widget_host_view_qt_delegate_quickwindow*`). [V] file exists; behaviour [M]. Whether Qt WebEngine's GPU thread is in-process: [M].

### 5.2 Qt Wayland Compositor (an app that is a Wayland compositor for its children)

- (a) What crosses is the Wayland protocol itself: client buffers via a "client buffer integration" (`wayland-egl` default, `linux-dmabuf-unstable-v1`), with a fallback: "it will fall back to using the 'shared memory' backend (based on wl_shm) ... will use CPU memory for sharing the graphics buffers and copy the data back and forth". [V] `BW/qtwayland/src/compositor/doc/src/qtwaylandcompositor-overview.qdoc`.
- (b) The app composites: `QWaylandQuickItem` "provides a Qt Quick item which represents the surface of a Wayland client", "fully integrated with all the features in Qt Quick" (animations, effects). [V] `qwaylandquickitem.cpp`, overview qdoc.
- (c) The item "will pass user input to the" client; properties `inputEventsEnabled`, `touchEventsEnabled`, `focusOnClick` ("whether the WaylandQuickItem should take focus when it is clicked or touched"). Subsurfaces (popups, etc.) become child items through a `subsurfaceHandler`. [V] `qwaylandquickitem.cpp`. Text-input/IME protocol support in the compositor module: [M] (extensions directory not in my sparse checkout).
- (d) `bufferLocked`: "As long as the buffer is locked, it will not be released and returned to the client"; `paintEnabled` separates painting from input. Resize goes through the shell protocol's configure/ack sequence [M] (standard xdg-shell; not read here).
- The doc states what the app must add on its own: "application life cycle, virtual keyboard input, security, and Inter-Process Communication". [V] overview qdoc.
- Constraint visible in the docs: the child must be a Wayland client and must be pointed at the app's socket (`--wayland-socket-name`, `XDG_RUNTIME_DIR`). [V] overview qdoc. macOS support of the compositor module: not verified; [M] it is a Linux-oriented module.

---

## 6. Command and pixel streams over a byte channel

### 6.1 Neovim external UI (`ui-ext`)

All [V] from `BW/neovim/runtime/doc/api-ui-events.txt` and `api.txt`.

- (a) **What crosses:** a stream of draw events over msgpack-RPC (the embedder starts `nvim --embed`, RPC on stdin/stdout). The base vocabulary is a cell grid: `grid_resize`, `grid_line` (row, start col, runs of cells with highlight ids and repeat counts), `grid_scroll`, `grid_cursor_goto`, `hl_attr_define`, `default_colors_set`. The UI process owns fonts, rasterisation and compositing.
- **Two levels in one protocol:** by option, elements can be "externalized": "presented by the UI itself rather than by Nvim". `ext_popupmenu`, `ext_cmdline`, `ext_tabline`, `ext_messages` send *semantic* events (`popupmenu_show items, selected, row, col, grid`); `ext_multigrid` sends per-window grids plus placement (`win_pos`, `win_float_pos` with anchor and z-index, `win_viewport`). "Nvim optionally sends various screen elements 'semantically' as structured events instead of raw grid-lines ... The UI must present such elements itself, Nvim will not draw them on the grid."
- **Capability negotiation:** options passed to `nvim_ui_attach`; "the active capabilities are the intersection of those requested" across attached UIs; `option_set` announces the result. Forward compatibility rule: "Clients must be prepared to ignore such extensions".
- (d) **Frame atomicity:** "Events must be handled in-order ... The user should only see the final state (when 'flush' is sent), not any intermediate state". **Resize is a request, not a command:** `nvim_ui_try_resize(width, height)`, answered by a `grid_resize` event "with the requested grid size or the maximum size if it exceeds size limits". This is an ack-by-event handshake where the content side has the final say on size.
- (c) **Input:** `nvim_input(keys)` (non-blocking, key notation strings), `nvim_input_mouse(button, action, modifier, grid, row, col)` (grid-relative), `nvim_paste`, `nvim_ui_set_focus(gained)`. Cursor shape arrives as data (`mode_info_set`, `mode_change`). `mouse_on/off`, `busy_start/stop`, `set_title`.
- (e) **Startup/lifetime:** "Nvim will pause before loading startup files ... Startup will continue when the UI invokes nvim_ui_attach()"; "The UI must handle user input by now: sourcing init.vim and loading buffers might lead to blocking prompts." There are `restart`, `suspend`, `connect` events.
- IME: the protocol has no composition events in the lists I read; the UI commits text through `nvim_input`. Composition display is therefore the UI's own business ([V] for absence in the event list; the practice is [M]).
- (f) The doc itself records a redesign: the original `ui-grid-old` events (`put`, `cursor_goto`, `scroll`, `highlight_set`, a stateful terminal-like model) are kept "for backwards compatibility" and "New UIs should implement ui-linegrid instead".

### 6.2 LSP / DAP as a shape

- JSON-RPC messages with `Content-Length` framing over the child's stdin/stdout; the server supplies *data* (diagnostics, completions, stack frames) and the host renders all of it; capabilities are exchanged in an `initialize` handshake; the host owns the process lifetime. [M] (specs not fetched; widely documented). Relevant only as the "no display crosses at all" end of the range. Zed's extension docs list debugger, language-server, MCP and agent-server extensions, all of this shape. [V] `BW/zed/docs/src/extensions.md` (list of extension kinds).

### 6.3 kitty graphics protocol

All [V] from `BW/kitty/docs/graphics-protocol.rst`.

- (a) **What crosses:** CPU pixels (RGB, RGBA, indexed, or PNG; optional zlib), with the *command* in an escape sequence in the tty byte stream and the *payload* by one of four media: `d` inline in the escape code, `f` a regular file, `t` a temp file the terminal deletes, `s` a POSIX/Windows **shared memory object** named in the escape code, which "The terminal emulator must read ... and then unlink and close". Offsets/sizes (`S`, `O`) select a sub-range. Shared memory and files only work for a local client; the doc has separate "Local client" and "Remote client" sections, and a query mechanism to discover which media work.
- (b) The terminal composites. Placement is separate from transmission (image id, placement id), with a `z` index: "Negative z-index values mean that the images will be drawn under the text", and a deeper band drawn under cell backgrounds. So host content (text) above and below foreign pixels is expressible.
- (d) The client learns cell and pixel size by `TIOCGWINSZ` or an escape query; there is no frame clock and no resize handshake. Placement interacts with the host's layout model (cursor movement after placement; "the exact positioning of the cursor is undefined" at scroll-area edges). "Unicode placeholders" (U+10EEEE cells) were added in 0.28.0 so that placement flows through anything that handles text (tmux, vim): the image is anchored to host layout items instead of absolute coordinates.
- (c) No input is defined by this protocol; input is the terminal's normal key/mouse reporting.
- (e)/(f) **Security pain is documented in the spec:** file paths "come from potentially untrusted sources", so terminals "must refuse to read any device/socket/etc. special files", "may refuse to read files in sensitive parts of the filesystem", and all read failures "must be reported with a single, identical, error response" so that a remote or sandboxed program cannot probe the filesystem. Images are host-side resources with explicit delete commands.

---

## 7. VS Code and Zed

### 7.1 VS Code webviews and custom editors

All [V] from `BW/vscode-docs/api/extension-guides/webview.md`.

- (a) The extension (running in the extension host process) supplies an **HTML string**: "Think of a webview as an `iframe` within VS Code that your extension controls." The host's own renderer (Chromium) renders it. No pixels, textures or draw commands cross from the extension. This works only because the host already *is* a browser.
- (b) Compositing, clipping, z-order, input, IME, a11y are the host browser's iframe machinery (section 2). [M] for the claim that it is an OOPIF/`<webview>` internally.
- **The boundary the extension sees is message passing:** `webview.postMessage()` (JSON-serialisable) one way, `acquireVsCodeApi().postMessage` the other; "scripts in a webview do not have access to the VS Code API".
- **Theming crosses as data:** body classes (`vscode-light`, `vscode-dark`, `vscode-high-contrast`), CSS variables for theme colours, a `data-vscode-theme-id` attribute. Context menus are contributed declaratively (`webview/context`) so "custom menus fit right in".
- (e) **Lifetime:** hidden webviews are *destroyed and recreated* by default: "The contents of webviews however are created when the webview becomes visible and destroyed when the webview is moved into the background." State survives via `getState`/`setState` or a serializer; `retainContextWhenHidden` keeps it alive but "has high memory overhead and should only be used when other persistence techniques will not work." `onDidDispose` on close.
- (f) Documented position: "Webviews are pretty amazing, but they should also be used sparingly and only when VS Code's native API is inadequate. Webviews are resource heavy and run in a separate context". Local resources need explicit URI conversion and `localResourceRoots`; CSP is recommended.
- Custom editors and webview views use the same webview: "almost everything covered here applies to the webviews used in custom editors and webview views as well."

### 7.2 Zed (gpui)

- Zed's documented extension kinds are languages, debuggers, themes, icon themes, snippets, MCP servers, agent servers, slash commands; none renders a surface. A grep of `docs/src/extensions/*.md` for webview/custom UI finds nothing. [V] `BW/zed/docs/src/extensions.md`, `docs/src/extensions/`.
- Issue #21208 "Webview via Extensions": **open** since 2024-11-26. [V*] https://github.com/zed-industries/zed/issues/21208 . Relayed content: the opener wrote that "there is still significant work to be done here and it's likely still a ways off"; a contributor who had built a webview on gpui with wry reported "The WebView will always render on top of the GPUI elements" and "On Linux with Wayland, the Wry can't be as a child window to use"; in December 2026 the same contributor wrote that "a native child view still renders above all GPUI content in its bounds", that "WebKitGTK cannot embed into another client's Wayland surface", and reported second-hand that a maintainer wanted the approach to "wait for a stronger retained-mode story in GPUI". The maintainer's own words were not on the page. Offscreen/texture rendering and CEF are not discussed there; Servo is mentioned once as a hope.
- PR #62379 "gpui: Add native window composition support": **closed without merge** (opened 2026-08-09, closed by a bot 2026-11-21 for process reasons). [V*] https://github.com/zed-industries/zed/pull/62379 . Relayed design: "Presentation is split into ordered surfaces so native content can sit between GPUI's base scene and overlay scene", mapped to AppKit subviews/CAMetalLayers on macOS, a DirectComposition visual tree on Windows, `wl_subsurface`s on Wayland, and child windows with SHAPE cutouts on X11 ("Cutouts are rectangular and leave out shadows"). "The example hosts a live WebView on macOS and Windows"; "On Linux it demonstrates an independently rendered wgpu surface, not a WebView"; "The native WebView example is a proof of the integration contract; it is not an extension-facing WebView API." This is Flutter's hybrid composition re-derived: split the host scene into below/above layers and let the system compositor interleave.
- Discussion #53403 "RFC: Visual Extension API" (community-authored): proposes that a wasm extension passes an **element tree** through WIT (`update: func(content: element-tree)`), events returning through callback ids; lists "Full webview support (GPUI-based rendering only)" as a non-goal and "WebView-based (VS Code approach)" as "Not chosen". A maintainer replied that it "is closely tied to our extensions roadmap", must be driven internally, and is "not something we're likely to get to in the near future." [V*] https://github.com/zed-industries/zed/discussions/53403 .
- Other threads found by search but not opened: discussions #6679, #37270, #40049, #48015, issue #10533. [S] (search-result summaries only).

---

## 8. Briefer precedents

- **Servo embedding API.** Servo is in-process: the embedder constructs a `WebView` with an `Rc<dyn RenderingContext>` and calls `paint()`, `resize()`, `set_hidpi_scale_factor()`, `notify_input_event()`, `notify_scroll_event()`, `set_focused()`, `notify_theme_change()`; `cursor()` is readable. `RenderingContext` is a GL-surface trait (`make_current`, `prepare_for_rendering`, `present`, `resize`, `read_to_image`, optional `create_texture`), with `WindowRenderingContext`, `OffscreenRenderingContext` (renders to a parent context via a callback) and `SoftwareRenderingContext`. [V] `BW/misc/servo-webview.rs`, `servo-rc.rs`. What crosses is therefore "render into a GL context I give you", which is a different shape from a buffer handle.
- **Slint + Servo example.** Slint runs on wgpu; the example takes Servo's surfman surface and imports it as a wgpu texture with per-backend code: Metal (IOSurface), Vulkan (ash + GL interop), DirectX. Pointer, key and URL events are translated in `events_utils`; a grep of the non-rendering sources finds no IME, cursor or clipboard handling. README: "Servo is still experimental and not ready for production use." [V] `BW/slint/examples/servo/` (README, `src/webview/rendering_context/{metal,vulkan,directx}.rs`, file list).
- **Verso / tauri-runtime-verso.** Verso's README: "Verso is currently no longer maintained ... unable to keep pace with these updates due to limited manpower and funding." tauri-runtime-verso runs a prebuilt `versoview` executable as the webview "because the Servo embedding APIs are quite low level", and lists a hard-coded `Origin` header for IPC as a security limitation. [V] `BW/misc/verso-readme.md`, `trv-readme.md`. How versoview's window is attached to the Tauri window: not read.
- **Tauri / wry child webviews.** A native child window/view of the platform webview. "Linux: This will create the webview as a child window of the parent window. Only X11 is supported. This method won't work on Wayland"; for both, use a GTK container (`build_gtk`). [V] `EW/wry/src/lib.rs` doc comments (around lines 54, 75-134, 1540-1572). Z-order consequence (always above the host's own rendering) is stated for gpui in Zed #21208 [V*]; wry's docs as read do not state it.
- **Firefox.** Content processes build a display list; "the shallow Display List needs to ... survive Interprocess Communication (IPC) and a language switch (C++ to Rust). The result is the WebRender Display List", rendered in a single GPU process; "if the GPU process crashes ... we can simply restart it, resend the display list, and the browser itself doesn't crash". The older path rasterised in the content process and shared buffers. [V] `BW/misc/ff-RenderingOverview.md` (mozilla-firefox/firefox `gfx/docs/RenderingOverview.md`). The doc may lag the code. Cross-process iframes (Fission) and input routing: not read.
- **Android `SurfaceControlViewHost`.** The embedded process hosts a view hierarchy on a `SurfaceControl` and sends a `SurfacePackage` to the host, which attaches it with `SurfaceView#setChildSurfacePackage`; that call "will not only reparent the Surface, but ensure the accessibility hierarchies are linked." A host token / input transfer token "allows the host and embedded to be associated with each other to allow transferring touch gesture and focus. This is also used for ANR reporting." The root view "will render in to the SurfaceControl, and receive input based on the SurfaceControls positioning on screen", laid out to a width/height given by the host. Package lifetime is "totally de-coupled" from the host object's. [V] `BW/misc/scvh.java`. This is the OS-layer shape with the OS doing input routing, a11y linking and liveness.
- **Jupyter comms / ipywidgets.** A comm is a symmetric message channel with an instance "on both sides" (`comm_open`, `comm_msg`, `comm_close`). ipywidgets syncs a **model**: the kernel sends state including `_model_module/_model_name/_view_module/_view_name`, and the frontend instantiates the corresponding view code; display is requested with a mimetype `application/vnd.jupyter.widget-view+json` carrying a `model_id`. [V] `BW/misc/jupyter-messaging.rst`, `ipyw-schema.md`. Nothing rendered crosses; the frontend must already have (or load) the view implementation.
- **COSMIC applets.** [M]: applets are separate processes whose surfaces are placed by the panel acting as a nested Wayland compositor. I fetched `libcosmic/src/applet/mod.rs` and the cosmic-panel README but they do not describe the mechanism, so this stays unverified.
- **iOS/macOS remote view controllers (extensions, `_UIRemoteViewController`, `NSRemoteView`).** [M]: the extension's layer tree is hosted in the host's window by the system render server; input is routed by the OS; the host sees an opaque view. No primary source reachable.
- **Unity / Unreal embedded browsers.** [M]: CEF OSR into an engine texture, same contract as section 3.

---

## 9. Taxonomy of boundary shapes (what crosses), and what each leaves to be solved separately

"Leaves open" means: the display mechanism does not answer it, and each precedent needed an additional mechanism.

### Shape A: an OS window / layer / compositor surface

The foreign content keeps its own native surface; the system compositor (or window server) interleaves it with the host's surface(s).

Evidence: Flutter HC and HCPP; Flutter iOS/macOS platform views; `FlutterLayer` list in the embedder API; `GtkGraphicsOffload`; Zed PR #62379; wry child webviews; Android `SurfaceControlViewHost`; iOS remote views [M].

- Host content above the foreign content requires **splitting the host scene** into at least a below layer and an above layer presented as separate surfaces (Flutter HC: "divided into two different Android Views"; Zed PR: base scene / native surface / overlay scene) [V], [V*].
- **Scene effects stop at the boundary:** clips, rounded corners, opacity, filters, non-affine transforms are either forwarded to the platform as "mutations" or unsupported (embedder.h mutations; HCPP's filter list; GtkGraphicsOffload's exclusion list; X11 rectangular cutouts) [V], [V*].
- **Two presentation clocks:** tearing unless host and system composition are synchronised (HC moved composition to the platform thread; HCPP needs API 34 transaction sync) [V].
- **Platform availability is uneven:** offload "only works on Linux with Wayland"; wry child windows "won't work on Wayland"; "WebKitGTK cannot embed into another client's Wayland surface" [V], [V*].
- What it gives for free: native input, IME, a11y and popups work as on the platform (HC: "least likely to have compatibility issues") [V]. Still open: gesture/focus arbitration with the host (Flutter gesture arena note) and cursor coordination (`FlutterCursorCoordinator`) [V].

### Shape B: a GPU buffer handle per frame (dmabuf / IOSurface / NT handle / VkImage), sampled by the host as a texture

Evidence: CEF `OnAcceleratedPaint`; Electron `useSharedTexture`; WebKit web-process-to-UI-process buffers; WPEPlatform `WPEBufferDMABuf`; WebKitGTK to `GdkDmabufTexture`; Qt WebEngine `Compositor::texture`; Qt Wayland Compositor / Wayland dmabuf; Flutter `Texture` (GL texture or pixel buffer); Slint+Servo (in-process variant).

- Host composites, so z-order, clip, transform, effects are the host's ordinary ones [V] (Flutter VD: "integrates well into the Flutter drawing system").
- Leaves open, each with its own sub-protocol in the precedents:
  - **Buffer lifetime and reuse.** Three different answers observed: (i) "valid only inside the callback, copy it" (CEF, pool-based) ; (ii) explicit `release()` against a bounded pool (Electron, capacity 10); (iii) registered buffers with frame-done and release-with-fence messages (WebKit, WPE). [V]
  - **Format negotiation:** fourcc + modifier + planes on Linux, colour space, alpha, flipped origin, device scale (`get_preferred_buffer_formats`; Electron texture info; Qt `textureIsFlipped`/`requiresAlphaChannel`; Flutter Linux "only accepts GL_RGBA8"). [V]
  - **Frame pacing:** host-driven begin-frame (CEF `SendExternalBeginFrame`, used by OBS), producer-driven with frame-done back-pressure (WebKit/WPE, Qt `readyToSwap`/`swapFrame`), or a fixed rate (CEF `windowless_frame_rate`). [V]
  - **Resize:** none of the texture-handle contracts I read pairs "host laid out at size S" with "this buffer is for size S" via an acknowledgement. CEF: `WasResized` then an asynchronous paint. Flutter `Texture`: scaled to fit. WebKitGTK draws the buffer at its own size. [V] Only viz (shape D) and Wayland's configure/ack [M] do this.
  - **Popups / secondary surfaces:** a `<select>` dropdown arrives as a second buffer plus a rect (CEF `PET_POPUP`, Electron `widgetType: popup`), or as child surfaces (Wayland subsurfaces → child items). OBS leaves it unimplemented. [V]
  - **All input:** pointer with coordinate translation, keyboard, focus in/out, pointer capture, scroll. Every consumer writes this translation layer (OBS, bevy_cef, Slint example, cefclient). [V]
  - **IME:** always a separate bidirectional contract: composition text in; caret/character rectangles, surrounding text, input purpose out (CEF Ime* + `OnImeCompositionRangeChanged`; `WPEInputMethodContext`; Chromium `TextInputManager`). Flutter VD shows what happens when the foreign side expects to own an OS input connection but is not the focused OS object. [V]
  - **Cursor shape, clipboard, drag and drop, accessibility:** each a separate channel (CEF `OnCursorChange`, `StartDragging`/`DragTarget*`, `CefAccessibilityHandler` tree with no platform objects; WPE cursor virtuals, `WPEClipboard`, `WPEViewAccessible`; Flutter VD a11y mirror tree). [V]
  - **Crash:** a notification channel plus the host deciding what to draw meanwhile (CEF `OnRenderProcessTerminated`). The last imported buffer's validity after producer death was not documented in what I read.

### Shape C: CPU pixels (shared memory, bitmap, file, inline bytes)

Evidence: CEF `OnPaint`; Electron `paint` with `NativeImage`; `WPEBufferSHM`; WebKit `DidCreateSHMBuffer`; wl_shm fallback in Qt Wayland; kitty graphics (`t=d/f/t/s`); Flutter `FlPixelBufferTexture`.

- Same open concerns as B, with simpler lifetime (copy semantics) and a per-frame upload cost that the docs call out (Electron: "slower"; Qt Wayland: "performance implications, especially on high density screens") [V].
- Present in every GPU-handle precedent as the **fallback** path (CEF, Electron, WebKit, WPE, Qt Wayland, Qt WebEngine software surface) [V].
- When the payload reference is a *name* (file path, shm name) in a command stream, the host must treat it as untrusted (kitty's rules on special files and uniform errors) [V].

### Shape D: compositor frames (quad lists + resource references) submitted to a shared compositor, embedded by surface id

Evidence: Chromium viz (OOPIF, guest views, Electron WebContentsView).

- Gives: no intermediate texture when merged (`allow_merge`), unified z-order, **atomic resize** via `LocalSurfaceId` + activation dependencies + deadline, fallback surface, back-pressure, hit-test regions submitted with frames, unguessable embed tokens [V].
- Requires: both sides speak the same frame format and share one GPU resource namespace and one compositor service; the format is internal to one codebase ([V] for the mojom being internal; the implication is mine).
- Leaves open: input routing state machines (capture, scroll bubbling, enter/leave across processes), IME state aggregation to the one native widget, a11y tree stitching by tree id, crash UI. All exist as separate browser-process machinery [V].

### Shape E: a display list / draw-command stream

Evidence: Firefox content → GPU process (WebRender display list); Neovim grid events; kitty's placement commands (command part).

- Gives: the host rasterises, so host fonts, scale, z-order and effects apply natively; GPU-side restart is "resend the display list" (Firefox) [V].
- Requires: the producer can express its output in the command vocabulary. Neovim's is a cell grid; Firefox's is WebRender's. A foreign web engine cannot emit either ([V] for the vocabularies; the inference is mine).
- Leaves open: resources referenced by commands (fonts, images) must exist on the host; versioning/capability negotiation (`ext_*` options, "must be prepared to ignore"); frame atomicity (`flush`); size negotiation (`nvim_ui_try_resize` answered by `grid_resize`); input still a separate set of calls [V].

### Shape F: a retained tree / model, rendered entirely by the host

Evidence: VS Code webviews (HTML string + postMessage); Neovim externalised widgets (`popupmenu_show` etc.); Jupyter widget models; Zed RFC element tree [V*]; LSP/DAP [M]; Horizon's existing wasm-DOM extensions (from the task statement).

- Gives: every UI concern (compositing, clipping, input, IME, a11y, theming) is the host's ordinary one; theming can cross as data (VS Code CSS variables) [V].
- Requires: the host already contains a renderer for the tree's language. VS Code can accept arbitrary HTML only because it is a browser. [V] (webview = iframe).
- Leaves open: state persistence across host-driven destruction (`getState`/`retainContextWhenHidden`), message-channel design, resource-loading policy and CSP [V]. Cannot host a foreign renderer at all; Zed's proposals in this shape explicitly exclude webviews [V*].

### Shape G (hybrid): foreign view lives in the native hierarchy but its drawing is redirected into a host texture

Evidence: Flutter TLHC; Flutter VD is a weaker form (separate invisible display).

- Aims at B's compositing with A's native input/a11y. Documented failure: any content that bypasses the redirected draw path (SurfaceView, some TextureViews) appears at the wrong place/z-order, and detection only works at creation time [V]. "Originally intended to replace both ... is now a third option" [V].

### Control-channel shapes observed alongside the display shape

| Channel | Precedents |
|---|---|
| In-process C/C++/Rust callbacks (the engine's browser process *is* the host process or a library in it) | CEF, Servo, Qt WebEngine, Flutter plugins |
| Typed IPC internal to one project | Chromium Mojo, WebKit IPC, Firefox IPDL [M] |
| A public windowing protocol | Wayland (Qt Wayland Compositor, COSMIC [M]) |
| RPC over stdio / socket | Neovim msgpack-RPC, LSP/DAP [M], Jupyter comms |
| In-band escape sequences | kitty graphics |
| JSON postMessage | VS Code webviews |
| OS object passing (binder parcel, mach port) | SurfaceControlViewHost, IOSurface handles |

In the CEF, Servo and Qt WebEngine precedents the "foreign renderer" API is consumed **in the process that owns the host scene**; the multi-process split is inside the engine. I found no precedent among those read where a CEF-like OSR contract (buffer handles + input + IME calls) is itself carried across a process boundary by a published protocol, other than Wayland (which is that, standardised, for a different client population) and WebKit's internal UI/web-process IPC. [V] for each precedent's placement; the "no precedent found" statement is limited to what was read here.

### Recurring facts across shapes (observations, not advice)

1. Every precedent where the host composites foreign pixels (B, C, G) ends up with IME as a distinct two-way contract containing at least: composition update, commit, cancel, and caret/character rectangles flowing back. [V] CEF, WPE, Chromium.
2. Popups from the foreign content are a separate deliverable in every pixel-based contract, and are the item most often left unimplemented by consumers. [V] CEF, Electron, OBS, bevy_cef.
3. Resize atomicity exists only where the embedder issues an identifier/serial for "the size I want" and can hold its own frame until the child answers or a deadline passes (viz). Pixel/texture contracts without it show stretched, stale or mismatched frames by construction. [V]
4. Each system kept a CPU-pixel fallback next to its GPU path. [V]
5. Flutter and GTK both document that the system-composited path forfeits scene effects, and both keep a host-composited path alongside it. [V]
6. Where the foreign side believes it is a first-class OS client (Android View in a VirtualDisplay), input/IME/a11y broke in ways that needed private-API workarounds; where the foreign side is designed to be driven (CEF OSR, WPE, Servo), the same concerns are explicit API surface instead. [V]

---

## 10. Not verified / gaps

- Chromium: the surface-synchronisation, InputVizard, inner-WebContents and MPArch design docs (Google Docs, unreachable); the history and removal reasons of BrowserPlugin-based `<webview>` [M]; keyboard-event routing rule to the focused frame [M]; OOPIF cursor, clipboard and DnD paths [M]; "sad frame" UI [M].
- Electron: whether WebContentsView is a native child window on any platform; whether offscreen mode exposes IME composition; shared-texture behaviour on resize.
- Flutter: how the Linux `fl_compositor_*` treats platform-view layers (the public Linux API has none); iOS specifics; api.flutter.dev / docs.flutter.dev pages.
- CEF: what happens to a previously imported shared texture when the GPU or render process dies; OBS retaining the opened texture beyond the callback versus CEF's "cannot be cached" rule (I saw both statements in source, did not resolve the discrepancy).
- WebKitGTK: the widget's input/IME/DnD/a11y forwarding code was not read. WPE: no DnD API found, absence not confirmed against upstream plans; resize pairing not found, absence not proven.
- Qt: doc.qt.io pages unreachable; Qt WebEngine input/IME delegate behaviour, GPU threading model; Qt Wayland Compositor text-input support and platform coverage.
- Zed: all three GitHub pages were read through a summarising fetch tool [V*], quotes not byte-checked; maintainer statements on #21208/#62379 are second-hand; discussions #6679, #37270, #40049, #48015 and issue #10533 were not opened.
- Firefox: only the rendering overview doc was read (it may be stale); Fission input routing not read.
- LSP/DAP, COSMIC applets, iOS/macOS remote view controllers, Unity/Unreal browsers: [M] only.
- tauri-runtime-verso: how the versoview process's output is attached to the host window.
