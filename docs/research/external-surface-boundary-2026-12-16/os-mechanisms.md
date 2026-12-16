# Host / external-process content boundary: OS and display-system mechanisms

Date: 2026-12-16. Scope: what shapes the boundary between Horizon (one wgpu 30 scene, vello 0.12, winit 0.31 beta; Linux and macOS) and an extension-started native process can take. Read-only research; nothing was built or run.

## Evidence marks

- **[V]** read by me in a primary source (spec XML, header, source file). Path and line given. Paths under `~reg/` are `/root/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/`; `E/` is `/tmp/claude-0/s/854032300025/scratchpad/engines-work/`; `B/` is `/tmp/claude-0/s/854032300025/scratchpad/boundary-work/`.
- **[S]** secondary: a README of a fork, a page read through the summarizing fetch tool (which paraphrases), or a search-result summary.
- **[M]** from memory, not verified here. Treat as a lead, not a fact.

Repository revisions read: wgpu-scry `6dbf00c` (2026-12-14), wgpu-graft `dfe35f5` (2026-12-15), cef `0b90c4d` (2026-12-15), cef-rs `6c4b3df`, WebKit `d74b724` (partial checkout), smithay `96e0fa2`, qtwayland `fedaa3a`, gtk `446a00e`, slint `446fcaf`, wayvr `b94c254`, bevy-dmabuf `4dc7718`, casilda fork RMTT/casilda `0360b01`. Chromium, WebKitGTK, AOSP and Microsoft docs files were fetched from `raw.githubusercontent.com` at `main` on 2026-12-16 into `B/os-raw/`.

---

## 0. The shapes, in one table

| Shape | What crosses the boundary | Host can draw above it in the one wgpu scene | Input / IME / clipboard / popups | Exists on |
|---|---|---|---|---|
| A. Buffer handoff over a private IPC | buffer handles (dmabuf fds, IOSurface Mach right, DXGI NT handle) + a frame/release protocol the two sides invent | yes (it is a texture) | all invented by the two sides | Linux, macOS, Windows |
| B. Host is a Wayland compositor for the child | the same buffers, but carried by standard Wayland protocols together with pacing, resize, scale, seat, IME, clipboard, popups | yes (client buffers become textures) | covered by protocol; host must implement the server side and bridge to its own OS input | Linux only |
| C. OS layer/visual hosting | an opaque token for a layer tree the OS compositor draws (CAContext id, SurfacePackage, DComp surface handle) | only if the host's own scene is split into layers above/below | varies; mostly routed by the OS | macOS (private or legacy API), Android, Windows |
| D. Window embedding | a child window id | no (child window sits above the parent's pixels) | routed by the window system | X11 (XEmbed), Win32 HWND |

Only A and B give "composited by the host, host UI above it, clipped and scrolled like any element" inside a single wgpu scene. C gives that only by cutting the host scene into several OS layers. D never gives it. [reasoning from the mechanisms below]

---

## 1. Linux: buffer handoff

### 1.1 dmabuf and `zwp_linux_dmabuf_v1`

- The protocol is a factory for dmabuf-backed `wl_buffer`s; interface version 6. [V] `~reg/wayland-protocols-0.32.13/protocols/stable/linux-dmabuf/linux-dmabuf-v1.xml:27`
- **Who allocates:** the client. It creates `zwp_linux_buffer_params_v1`, `add`s one fd per plane, then `create`/`create_immed`. The server only imports. [V] same file `:63-83`
- **Lifetime promise:** the fds "will stay valid for the whole lifetime of the wl_buffer. This means the server may at any time use those fds to import the dmabuf into any kernel sub-system". [V] `:53-56`
- **Multi-plane:** "All planes required by the format must be given exactly once"; all planes use the same modifier. [V] `:200-201`, `:249-252`
- **Modifiers:** 64-bit layout modifier, as in DRM AddFB2. `DRM_FORMAT_MOD_INVALID` is allowed "for legacy support" and means an implicit modifier. [V] `:136-144`, `:241-243`, `:572-578`
- **Negotiation:** since v4 the server advertises format+modifier pairs through `zwp_linux_dmabuf_feedback_v1` as preference tranches per target device, via a shared format table; a tranche may be "sampling" or "scanout". [V] `:420-449`, `:470-484`, `:531-549`
- **Alpha:** "pre-multiplied alpha is used for pixel values" unless another extension says otherwise. [V] `:84-85`
- **Sync default:** "Unless specified otherwise in another protocol extension, implicit synchronization is used. In other words, compositors and clients must wait and signal fences implicitly passed via the DMA-BUF's reservation mechanism." [V] `:87-90`
- **Release:** `wl_buffer.release` is "Sent when this wl_buffer is no longer used by the compositor"; if it arrives before the frame callback the client may reuse the buffer at once, which is typical "when the compositor maintains a copy of the wl_surface contents, e.g. as a GL texture". [V] `~reg/wayland-client-0.31.15/wayland.xml:551-567`. For a zero-copy dmabuf import the host holds the buffer until it has stopped sampling it, so the client needs at least two buffers. [reasoning]

### 1.2 Explicit sync

- `wp_linux_drm_syncobj_v1` (staging): per commit the client sets an **acquire** timeline point "that must be signalled before the compositor may sample from the buffer" and a **release** point the compositor signals "when it has finished its usage of the buffer". Both are mandatory once the surface has the sync object. Release points may be signalled out of order. [V] `~reg/wayland-protocols-0.32.13/protocols/staging/linux-drm-syncobj/linux-drm-syncobj-v1.xml:40-46`, `:145-152`, `:180-203`, `:210-234`
- The older `zwp_linux_explicit_synchronization_v1` (per-commit acquire fence fd, `fenced_release`/`immediate_release` events) is what WPEPlatform's Wayland backend still binds and uses. [V] `E/webkit/Source/WebKit/WPEPlatform/wpe/wayland/WPEDisplayWayland.cpp:353-354`, `WPEViewWayland.cpp:540-553`, `:581-590`
- Chromium's Ozone/Wayland binds `wp_linux_drm_syncobj_manager_v1`. [V] `B/os-raw/cr_wl_conn.cc:685-691`
- Smithay implements `drm_syncobj` but has no module for the older explicit-synchronization protocol. [V] directory listing `B/smithay/src/wayland/` (has `drm_syncobj`, `dmabuf`, no `explicit_synchronization`)
- Consequence: under a smithay-based host, WPE would fall back to implicit sync; Chromium could use syncobj if the host offers it. [reasoning from the three facts above]

### 1.3 wl_shm, memfd

- `wl_shm` is the mandatory baseline: Chromium refuses to start without `wl_compositor`, `wl_shm` and a shell. [V] `B/os-raw/cr_wl_conn.cc:278-289`
- Qt documents the cost: the shm fallback "will use CPU memory for sharing the graphics buffers and copy the data back and forth as needed. This has performance implications, especially on high density screens". [V] `B/qtwayland/src/compositor/doc/src/qtwaylandcompositor-overview.qdoc` (section "Running the Wayland compositor")
- Cost shape: shm/memfd is a CPU readback on the producer (if it rendered on GPU) plus a CPU-to-GPU upload on the host, every frame. [M] for magnitude; no measurement taken.
- memfd as such is only the allocation primitive behind shm pools. [M]

### 1.4 Importing a dmabuf into wgpu 30 today

What wgpu itself ships:

- `wgpu_hal::vulkan::Device::texture_from_dmabuf_fd(fd, desc, drm_modifier, stride, offset)` exists in wgpu-hal 30.0.2. Doc comment: "Currently only supports single-plane DMA-bufs." It builds a `VkImage` with `ImageDrmFormatModifierExplicitCreateInfoEXT` and `DRM_FORMAT_MODIFIER_EXT` tiling, imports the fd with a dedicated allocation, and Vulkan takes the fd on success. [V] `~reg/wgpu-hal-30.0.2/src/vulkan/device.rs:514-600`, `:606-668`
- It is gated on `Features::VULKAN_EXTERNAL_MEMORY_DMA_BUF` (bit 63), which the adapter reports when `VK_KHR_external_memory_fd`, `VK_EXT_external_memory_dma_buf` and `VK_EXT_image_drm_format_modifier` are all present; wgpu-hal enables those extensions itself when the driver has them. [V] `~reg/wgpu-types-30.0.2/src/features.rs:1232-1246`, `~reg/wgpu-hal-30.0.2/src/vulkan/adapter.rs:1061-1066`, `:1344-1357`
- The general escape hatch is `vulkan::Device::texture_from_raw(vk_image, desc, drop_callback, memory)` plus `wgpu::Device::create_texture_from_hal::<Vulkan>(hal_texture, desc, initial_state)`; both `unsafe`. [V] `~reg/wgpu-hal-30.0.2/src/vulkan/device.rs:286-318`, `~reg/wgpu-30.0.2/src/api/device.rs:325-345`
- The hal exposes `queue_family_index()`, `raw_device()`, `raw_physical_device()` "for constructing memory barriers needed for queue family ownership transfer when external memory is involved". [V] `~reg/wgpu-hal-30.0.2/src/vulkan/device.rs:813-830`

What is missing in wgpu:

- No safe API. The tracking issue "Texture memory import API" gfx-rs/wgpu#2320 (opened 2021-12-26) is still open; a 2026-09 comment plans an OpenGL equivalent of `texture_from_dmabuf_fd`. [S] fetched through the summarizing tool
- No multi-plane or disjoint import in the wgpu-hal helper. [V] doc comment cited above
- No sync at all: wgpu-hal 30 does not enable `VK_EXT_queue_family_foreign`, `VK_KHR_external_semaphore_fd` or `VK_KHR_external_fence_fd` (grep of `~reg/wgpu-hal-30.0.2/src/vulkan/adapter.rs` finds only the three memory extensions). [V] An importer that wants a foreign-queue acquire or a sync_file wait must create the device through the hal with an extension callback, or reach the raw device.
- GLES backend: only `gles::Device::texture_from_raw(gl_name, ...)`; the app would have to do `eglCreateImage` + `glEGLImageTargetTexture2DOES` on wgpu's context itself. [V] `~reg/wgpu-hal-30.0.2/src/gles/device.rs:125-150`; no dmabuf/EGLImage symbol in `gles/egl.rs`
- Horizon's device comes from `wgpu_context` 0.11 via plain `adapter.request_device`. [V] `~reg/wgpu_context-0.11.0/src/lib.rs:47-66`. Adding device extensions beyond what wgpu-hal enables would need that path changed.

Real code that does it:

- **grafting** (`wgpu-graft`), `vulkan_dmabuf.rs`: owns "explicit DRM-modifier image creation, external-memory import, memory-type selection, shared-fd multi-plane handling, and foreign-queue acquisition". Requires four device extensions including `VK_EXT_queue_family_foreign`; provides `create_dmabuf_host_context` that opens the device through the hal with a callback pushing those extensions. Foreign acquisition records a `QUEUE_FAMILY_FOREIGN_EXT -> local` barrier through `CommandEncoder::as_hal_mut` and registers `TextureUses::RESOURCE` as the initial state; that registration "requires wgpu 30". Disjoint multi-fd layouts are rejected with a specific error. [V] `B/wgpu-graft/grafting/src/vulkan_dmabuf.rs:7-12`, `:20-27`, `:312-319`, `:407-415`, `:601-660`, `:696-730`, tests `:853`
- **scrying** (`wgpu-scry`), `native_frame/dmabuf.rs`: policy on top of grafting for WPE. Maps WPE's `DRM_FORMAT_MOD_INVALID` to `DRM_FORMAT_MOD_LINEAR`; when the producer gives a semaphore fd it imports it with `vkImportSemaphoreFdKHR` and drains it in a direct queue submit before import. The code's own comment says the required serialization of that submit against wgpu's queue is not done yet. [V] `E/wgpu-scry/scrying/src/native_frame/dmabuf.rs:29-30`, `:52-65`, `:96-140`
- scrying README: "Linux WPE via DMABUF into Vulkan"; WebKitGTK 4.1/6.0 only via CPU snapshot; WPE producer is headless, fixed-size at construction, touch blocked; "crash recovery for webkit6/WPE" and "broader IME parity" are open. [V] `E/wgpu-scry/README.md` (Status section)
- **cef-rs** `osr_texture_import`: Linux dmabuf via Vulkan `texture_from_raw` + `create_texture_from_hal` with explicit modifier; macOS IOSurface via Metal; Windows D3D11 shared handle. It "Copies CEF shared textures into application-owned wgpu textures and waits for completion before CEF can reuse the source". [V] `E/cef-rs/cef/src/osr_texture_import/mod.rs:1-12`, `dmabuf.rs:146-222`, `iosurface.rs:130-155`, `vulkan.rs:1,57`
- **bevy-dmabuf** (used by Stardust XR server): imports through `wgpu::hal::vulkan::Device::texture_from_raw`, handles `DISJOINT` multi-plane; has a TODO "might want to use vk::QUEUE_FAMILY_FOREIGN_EXT instead". [V] `B/os-clones/Schmarni-Dev_bevy-dmabuf/src/import.rs:267`, `:532-540`, `:768-790`. Stardust's server pins a **forked wgpu** on a branch named `even_worse_explicit_sync`. [V] `B/os-raw/stardust_cargo.toml:58-62`. Whether Stardust's server still hosts a Wayland server in this tree: not verified (no `src/wayland` directory at `ed793e8`).
- **wayvr** (VR overlay app): takes smithay `Dmabuf`s and imports them into its own Vulkan renderer (vulkano), not wgpu. [V] `B/os-clones/wlx-team_wayvr/wayvr/src/backend/wayvr/image_importer.rs:116-153`
- **Slint's Servo example** is in-process, not cross-process: Servo renders with surfman GL, and the Vulkan path shares an `OPAQUE_FD` Vulkan image with GL and blits into it; the Metal path wraps surfman's IOSurface. [V] `B/slint/examples/servo/src/webview/rendering_context/vulkan.rs:61-186`, `metal.rs:74-148`
- Not examined: cosmic-comp, GStreamer wgpu importers.

Costs:

- The import itself is zero-copy: the `VkImage` is bound to the dmabuf's memory. [V] wgpu-hal code above
- **vello adds a copy.** `vello::Renderer::register_texture` requires `Rgba8Unorm` and `COPY_SRC` "because the data will be copied into Vello's image atlas at the start of each frame", and "The texture is assumed to have unpremultiplied alpha". [V] `~reg/vello-0.12.1/src/lib.rs:562-574`. dmabuf content is premultiplied and usually BGRA-ordered (ARGB8888/XRGB8888). So with vello 0.12 as the compositor, a foreign frame costs at least one GPU copy per host frame, and format/alpha have to be reconciled; or the region is composited outside vello in a separate wgpu pass. [reasoning from the two cited facts; the BGRA claim for typical producers is [M]]
- Sync waits: with implicit sync the wait is inside the driver, if the driver honours it. With an explicit fence the host either blocks (scrying drains the semaphore in a submit) or defers using the frame.
- A CEF PR states that NVIDIA's GL and Vulkan drivers "don't wait on implicit fences when importing a dma-buf", so consumers "could read frames that hadn't been drawn yet". [S] chromiumembedded/cef PR #4314, via summarizing tool

---

## 2. Linux: the host is a Wayland compositor for the child

### 2.1 What exists

- **Chromium Exo.** "Exo implements a display server on top of the Aura Shell. It uses the Wayland protocol to communicate with clients." Clients: ARC++ and Crostini. [V] `B/os-raw/cr_exo_readme.md:1-9`. This is an application (the ChromeOS browser/shell process) acting as Wayland server and compositing client buffers in its own compositor. It needed Chromium-specific extensions (`zaura_shell`, `zcr_remote_shell`) and treats the protocol as a stable, version-skewed API. [V] same file `:17-24`, `B/os-raw/cr_exo_wl_readme.md:20-27`
- **Qt Wayland Compositor.** "An API to develop display servers that support the Wayland protocol"; "Typically, a compositor written with Qt Wayland Compositor becomes a subsystem inside a larger application manager process"; QML and C++ APIs; XdgShell, IviApplication, QtShell, WlShell; client buffer integrations `wayland-egl`, `linux-dmabuf-unstable-v1`, shm fallback; `--wayland-socket-name`. The `minimal-qml` example is 62 lines. [V] `B/qtwayland/src/compositor/doc/src/qtwaylandcompositor-overview.qdoc`, `qtwaylandcompositor-shellextensions.qdoc`, `examples/wayland/minimal-qml/main.qml`. Licence line in the doc: "available under commercial licenses from The Qt Company"; the open-source licence terms were not checked.
- **Casilda.** "A simple Wayland compositor widget for Gtk 4 which can be used to embed other processes windows in your Gtk 4 application", built on wlroots, created for Cambalache; the client connects through `WAYLAND_DISPLAY=<socket>`. [S] README of the fork RMTT/casilda (gitlab.gnome.org was refused). In that fork the widget is about 2,000 lines of C: it creates a wlroots GLES2 renderer on GTK's EGL context or a pixman renderer, a `wlr_scene`, a custom output, `wlr_compositor` v5, subcompositor, data device, xdg_shell v3, xdg_activation, a seat, and hands the result to GTK as a `GdkTexture`. [V] for the fork: `B/os-clones/RMTT_casilda/src/casilda-compositor.c:355-395`, `:1194-1197`, `:1938-2006`
- **wayvr.** A non-compositor application (VR overlay) that embeds smithay with features `wayland_frontend`, `xwayland`, `desktop`, `backend_vulkan` and no smithay renderer. It implements Compositor, Seat, Buffer, PointerConstraints, DnD, DataDevice, Selection, XdgShell, Shm, Output, Dmabuf, PrimarySelection, data-control, and decoration handlers. The module is about 6,000 lines including input capture, window management and client/process handling. [V] `B/os-clones/wlx-team_wayvr/wayvr/Cargo.toml:101-110`, `wayvr/src/backend/wayvr/comp.rs:254-928`, `wc -l wayvr/src/backend/wayvr/*.rs`
- **emskin.** Inverts the relation: "wraps Emacs inside a nested Wayland compositor so that any program ... can be embedded into Emacs windows"; smithay-based (a fork branch `emskin-patches`), IME shared with the host, bidirectional clipboard sync, X11 clients through `xwayland-satellite`. [V] `B/os-raw/emskin.md:13`, `:28-34`, `B/os-raw/emskin_cargo.toml`. Shape: the compositor is the outer process and the "host" app is one of its clients, driven over an IPC.
- **smithay as a library.** "Smithay is not a framework and does not impose constraints. You are never required to use components you don't need." `wayland_frontend` is a separate feature from every backend and renderer. The dmabuf module hands the app a `Dmabuf` in `DmabufHandler::dmabuf_imported` and the app decides how to import it. `smallvil`, the minimal example compositor, is 1,373 lines. [V] `B/smithay/README.md`, `Cargo.toml` features, `src/wayland/dmabuf/mod.rs:1-70`, `wc -l smallvil/src`
- Protocols smithay has server-side helpers for: compositor, shm, dmabuf, drm_syncobj, presentation, fractional_scale, viewporter, seat, text_input, input_method, selection (data device, primary), cursor_shape, shell (xdg), pointer_constraints, relative_pointer, xdg_activation, single_pixel_buffer, and more. [V] `ls B/smithay/src/wayland`
- **GTK.** `GdkDmabufTextureBuilder` "Constructs Gdk.Texture objects from DMA buffers" (fourcc, modifier, per-plane fd/offset/stride; accepts the invalid modifier). `GtkGraphicsOffload` "Bypasses gsk rendering by passing the content of its child directly to the compositor"; it is prohibited by clipping such as rounded corners, translucent content, non-trivial transforms and filters, and "is most efficient if there are no controls drawn on top". [V] `B/gtk/gdk/gdkdmabuftexturebuilder.c:57-110`, `B/gtk/gtk/gtkgraphicsoffload.c:35-73`. Offload is shape C on Linux (a subsurface); the texture is shape A.
- **WebKitGTK to GTK4** is shape A with a private IPC, not Wayland: the web process announces buffers (`didCreateDMABufBuffer` with fds, fourcc, modifier, strides, offsets; or `didCreateSHMBuffer`), then sends `frame(bufferID, damageRects, renderingFenceFD)`; the UI process builds a `GdkDmabufTexture` with update region, waits on the fence fd, snapshots it with `gtk_snapshot_append_texture`, and answers `FrameDone` and `ReleaseBuffer`. [V] `B/os-raw/wk_abs.cpp:295`, `:377-415`, `:784-852`, `:345` (WebKit `main`, `Source/WebKit/UIProcess/gtk/AcceleratedBackingStore.cpp`)
- **wlroots** as the library under casilda: [S] via the fork. Its own documentation was not fetched.
- No Rust example was found of an in-app nested compositor that renders client surfaces into **wgpu** textures specifically. The closest verified pieces are wayvr (smithay to vulkano) and bevy-dmabuf (dmabuf to wgpu via hal). 

### 2.2 Which protocol covers which concern

All [V] against the XML unless marked; "covers" means the wire contract exists, not that the host gets the behaviour without code.

| Concern | Protocol | Note |
|---|---|---|
| Buffers | `wl_shm`, `zwp_linux_dmabuf_v1` | section 1 |
| Sync | implicit; `wp_linux_drm_syncobj_v1`; legacy explicit-sync | section 1.2 |
| Frame pacing | `wl_surface.frame`: "a good time to start drawing a new frame", for "throttling redrawing operations" (`wayland.xml:1628-1642`); `wp_presentation` for presented/discarded feedback (WPE uses it for statistics, `WPEViewWayland.cpp:407-440`) | the host decides when to fire callbacks: this is how the host throttles or stops a hidden child |
| Resize handshake | `xdg_toplevel.configure` + `xdg_surface.configure(serial)`; the client must `ack_configure` before the commit that applies it (`xdg-shell.xml:560-572`, `:598-616`, `:1144-1148`) | gives the host a way to know which buffer matches which size |
| Scale | `wp_fractional_scale_v1.preferred_scale` in 120ths (`fractional-scale-v1.xml:92-99`), `wp_viewporter`, `wl_output` scale | Chromium binds FractionalScaleManager and wp_viewporter (`cr_wl_conn.cc:160`, `:718`) |
| Keyboard, pointer, touch | `wl_seat` | the host synthesizes events from its own winit input; keymap is sent as an xkb keymap fd [M] |
| IME | `zwp_text_input_v3` (enable/disable, surrounding text, content hints, cursor rectangle) (`text-input-unstable-v3.xml:88-218`) | smithay's text_input is designed to pair with an `input_method` **client** ("usually used in conjunction with the input method module", `B/smithay/src/wayland/text_input/mod.rs:1-6`); a host that wants to feed its own winit IME into the child must act as that input method itself. Not verified how much of smithay supports that directly. |
| Clipboard, DnD | `wl_data_device_manager` | host bridges to the outer clipboard; wayvr uses `smithay-clipboard` for that (`wayvr/Cargo.toml:112`) |
| Cursor | `wp_cursor_shape_v1` (`cursor-shape-v1.xml:25,66,138`), or a cursor surface via `wl_pointer.set_cursor` | the host maps it to its own cursor |
| Popups | `xdg_popup` with positioner | popups arrive as separate surfaces the host must place; casilda creates scene nodes for them (`casilda-compositor.c:1837`) |
| Pointer lock | `zwp_pointer_constraints_v1`, `zwp_relative_pointer_manager_v1` | both engines bind them |

Not covered by any Wayland protocol: accessibility (AT-SPI goes over D-Bus, outside the compositor) [M]; child crash/lifetime beyond the socket closing [reasoning].

### 2.3 Can Chromium/CEF and WPE be clients of a private socket?

- **WPE (WPEPlatform Wayland):** yes by construction of the API. `wpe_display_wayland_connect(display, name, error)` calls `wl_display_connect(name)`. It binds `wl_compositor` (≤5), `xdg_wm_base` (v1), `wl_seat`, `wl_output` (≤2), `wl_shm`, `wl_data_device_manager` (≤3), `zwp_linux_dmabuf_v1` (≤4), `zwp_linux_explicit_synchronization_v1`, text-input v1 and v3, pointer constraints, relative pointer, and optionally `wp_presentation` and xdg-decoration. Each frame: `wl_surface_attach`, optional acquire fence, `damage_buffer`, `wl_surface_frame`. It asks for server-side decoration because "painting client-side decorations is not supported". No `xdg_popup` use was found in the Wayland backend. [V] `E/webkit/Source/WebKit/WPEPlatform/wpe/wayland/WPEDisplayWayland.cpp:323-372`, `:779-796`, `WPEViewWayland.cpp:554-606`, `WPEToplevelWayland.cpp:560-568`
- **Chromium Ozone/Wayland:** connects with `wl_display_connect(nullptr)`, so the socket is chosen by environment. Hard requirements: `wl_compositor`, `wl_shm`, a shell (`xdg_wm_base`). It binds many optional globals: `wl_subcompositor`, viewporter, presentation, linux-dmabuf, drm-syncobj, fractional scale, cursor shape, text-input v1/v3, data device, primary selection, pointer constraints/gestures, relative pointer, xdg-decoration, xdg-activation, xdg-output, single-pixel buffer, and others. "The browser process is the sole Wayland client"; the GPU process allocates buffers and registers them through the browser process. [V] `B/os-raw/cr_wl_conn.cc:158-215`, `:278-289`, `:648-816`, `B/os-raw/cr_ozone_wl_readme.md`
- That `wl_display_connect(NULL)` honours `WAYLAND_DISPLAY`/`WAYLAND_SOCKET`: [M] (the libwayland source fetch returned 404). Casilda's README shows the pattern with `WAYLAND_DISPLAY=/tmp/casilda-example.sock`. [S]
- Whether a **windowed CEF** build runs correctly against a minimal private compositor was not tested and no primary source was found. Chromium binding `wl_subcompositor` suggests the host must be ready to composite subsurface trees. [reasoning; extent [M]]
- A related CEF fact: on Linux, shared-texture OSR "works only when Chromium runs on the Wayland or X11 Ozone platform"; headless Ozone returns pixmaps with no buffer; closed "not planned" in CEF, with a Chromium-side opt-in `--render-node-override` reported for M161. [S] chromiumembedded/cef#4356 via summarizing tool. So even the OSR path may want a display connection, which a private compositor socket could supply.

### 2.4 Cost of being a compositor

- Lower bound seen: smallvil 1,373 lines (with smithay's own renderer and winit backend). [V]
- A real embedded one without smithay's renderer: wayvr about 6,000 lines. [V]
- Casilda fork on wlroots: about 2,000 lines of C. [V]
- Work the host cannot avoid, read off those three: socket and client lifecycle; surface tree with subsurfaces; xdg toplevel and popup roles; buffer import (section 1.4) and release; frame callback scheduling; seat with focus and serials; translating host input and IME; clipboard bridge; cursor; damage. [reasoning from the handler lists]
- Pain points seen in the sources:
  - emskin depends on a patched smithay fork. [V] `emskin_cargo.toml`
  - Stardust depends on a forked wgpu for explicit sync. [V]
  - Exo had to add private protocol extensions and freeze them as API. [V]
  - smithay's default feature set pulls in udev, libinput, libseat, gbm; an in-app use must turn defaults off. [V] `B/smithay/Cargo.toml:92`
- Linux only. On macOS there is no Wayland client stack in CEF or WPE, so shape B cannot be the common boundary; at most it is the Linux implementation of a boundary that is defined in other terms. [reasoning; "no Wayland backend on macOS builds of Chromium/WPE" is [M]]

---

## 3. macOS

### 3.1 IOSurface across processes

- `IOSurfaceCreateMachPort(surface) -> mach_port_t` and `IOSurfaceLookupFromMachPort(port)` are public. [V] `B/os-crates/x-objc2-io-surface-0.3.2/.../src/generated/IOSurfaceRef.rs:781-800` (bindings generated from the SDK headers)
- `IOSurfaceCreateXPCObject` / `IOSurfaceLookupFromXPCObject` exist in the SDK; the Rust bindings skip them ("Needs xpc_object_t"). [V] `.../objc2-io-surface-0.3.2/translation-config.toml:15-17`. The `IOSurface` Objective-C class conforms to `NSSecureCoding`. [V] `.../generated/objc2.rs:170`
- Global lookup: `kIOSurfaceIsGlobal` is deprecated with the message "Global surfaces are insecure". `IOSurfaceLookup(IOSurfaceID)` itself carries no deprecation attribute in the bindings. [V] `IOSurfaceRef.rs:133-136`, `:352-361`. That a non-global surface cannot be found by id from another process: [M].
- Use counts (`IOSurfaceIncrementUseCount`, `IsInUse`) exist for pool recycling. [V] `:835-862`
- Chromium's own boundary for this: `gfx::CALayerParams { ca_context_id | io_surface_mach_port, pixel_size, scale_factor, ca_context_fence_mach_port }`; the receiver calls `IOSurfaceLookupFromMachPort`. [V] `B/os-raw/cr_ca_layer_params.h`, `B/os-raw/cr_display_ca_layer_tree.mm:84-100`
- grafting's rule: "Transport must move an actual Mach send right, never its process-local name"; it exports with `IOSurfaceCreateMachPort` and deallocates the right after lookup. [V] `B/wgpu-graft/grafting/src/metal_surface.rs:2-7`, `:146-161`
- How a Mach send right gets from an arbitrary child to the host (bootstrap server, XPC service, or port inheritance) was not researched. [open]

### 3.2 IOSurface into Metal and wgpu

- `-[MTLDevice newTextureWithDescriptor:iosurface:plane:]` is public. [V] `B/os-crates/x-objc2-metal-0.3.2/.../generated/MTLDevice.rs:987-997`
- wgpu-hal: `metal::Device::texture_from_raw(raw MTLTexture, format, raw_type, array_layers, mip_levels, copy_size, drop_callback)` then `create_texture_from_hal::<Metal>`. [V] `~reg/wgpu-hal-30.0.2/src/metal/device.rs:415-433`
- Done this way in grafting (`metal_surface.rs:228-296`), cef-rs (`iosurface.rs:130-155`) and Slint's Servo example (`metal.rs:106-148`). [V]
- Sync: IOSurface carries no fence. grafting documents its `MTLSharedEvent` synchronizer as "precautionary", states IOSurface coherence is implicit on Apple silicon, and notes the wait is CPU-side because wgpu-hal does not expose the Metal command queue for `encodeWaitForEvent`. [V] as that project's statement, `B/wgpu-graft/grafting/src/sync_metal.rs:13-26`; the underlying coherence claim is theirs, not checked against Apple documentation.
- Alternative public path: `newSharedTextureWithDescriptor:` / `newSharedTextureWithHandle:`; "can be shared between process boundaries but not between different GPUs", handle passed "through ... XPC". [V] `MTLDevice.rs:1009-1041`, `MTLTexture.rs:740`
- This is shape A: the host owns the texture and can draw anything above it. The vello copy and format constraints of section 1.4 apply equally.

### 3.3 Remote layer hosting

- **Private:** `CAContext` (`+contextWithCGSConnection:options:`, `contextId`, `layer`, `createFencePort`, `setFencePort:`) and `CALayerHost` (`contextId`). Chromium declares them itself in `ui/base/cocoa/remote_layer_api.h` and uses `CALayerHost` in the browser process to show a layer tree rooted in the GPU process. WebKit declares the same SPI and uses `[CAContext contextWithCGSConnection:...]` / `remoteContextWithOptions:` in `LayerHostingContext`. [V] `B/os-raw/cr_ca_layer.h`, `B/os-raw/cr_display_ca_layer_tree.mm:124-139`, `B/os-raw/wk_qcspi.h:87-117,216-217`, `B/os-raw/wk_layerhost.mm:59-78,160-170`
- **Public but old:** `CARemoteLayerServer` (`sharedServer`, `serverPort`) and `CARemoteLayerClient` (`initWithServerPort:`, `clientId`, `layer`), plus `+[CALayer layerWithRemoteClientId:]`. Present in the current SDK-derived bindings with no deprecation attribute. [V] `B/os-crates/x-objc2-quartz-core-0.3.2/.../generated/CARemoteLayerClient.rs`, `CARemoteLayerServer.rs`. Its practical limits and whether anyone still ships on it: not verified.
- **ExtensionKit:** `EXHostViewController` is public on macOS: "A view controller that hosts remote views provided by an extension", "Attempts to connect to the extension over XPC". [V] `B/os-raw/exk/objc2-extension-kit-0.3.2/src/generated/EXHostViewController.rs`. That the remote side must be a system-launched app extension bundle rather than an arbitrary child process: [M]. ViewBridge / `NSRemoteView` being private: [M].
- All three are shape C: WindowServer composites the remote layer. The host does not get a texture. To have host UI above the foreign content, the host's own output must be at least two layers (content below, overlay above), i.e. two `CAMetalLayer`s or surfaces and a scene split by z-order; clipping to rounded or scrolled regions becomes layer masking done by Core Animation, not by the wgpu scene. [reasoning]

### 3.4 CEF OSR `OnAcceleratedPaint`

- Per-OS struct `cef_accelerated_paint_info_t`: macOS has `shared_texture_io_surface` (a `void*`, an `IOSurfaceRef` in the calling process) + `format` + common extra; Linux has up to 4 planes of `{stride, offset, size, fd}`, `plane_count`, `modifier`, `format`; Windows has an NT `HANDLE` "instantiated without a keyed mutex". [V] `E/cef/include/internal/cef_types_mac.h:81,163-183`, `cef_types_linux.h:155-212`, `cef_types_win.h:133-154`
- Contract: "The underlying implementation uses a pool to deliver frames ... The handle's resource cannot be cached and cannot be accessed outside of this callback. It should be reopened each time this callback is executed and the contents should be copied to a texture owned by the client application." [V] `E/cef/include/cef_render_handler.h:152-173`. So CEF OSR is zero-copy to import but one GPU copy by contract, inside the callback.
- Mechanism: frames come from viz's frame-sink video capturer (`CefVideoConsumerOSR::OnFrameCaptured`), i.e. a capture of the compositor output into a pooled GPU memory buffer, not the compositor's own swap buffers. On Linux it requests `kPreferSharedImageWithNativeHandle`, elsewhere `kPreferMappableSharedImage`. Metadata includes capture counter, update rect, content rect, timestamp. [V] `E/cef/libcef/browser/osr/video_consumer_osr.cc:51-61`, `:96-213`
- The callback runs in the CEF browser process. In Horizon's case that is the extension's child, not the host, so the frame needs a second hop (dup the fds / create a Mach right) to reach the host, and the "valid only inside the callback" rule means the child must copy first or hold the callback. [reasoning from the contract]
- The header comment on `shared_texture_enabled` still says "Currently only supported on Windows (D3D11)" in both the Linux and macOS headers, while the implementation has Apple and Linux branches and cefclient sets the flag on GTK and macOS. [V] `cef_types_linux.h:128-133`, `cef_types_mac.h:131-136`, `video_consumer_osr.cc:185-213`, `E/cef/tests/cefclient/browser/browser_window_osr_mac.mm:1770`. Treat the comment as stale; runtime behaviour on macOS not tested here.
- Electron documents the same data: `ioSurface` "is local to current process (not global)", Linux `nativePixmap` planes + `modifier`, a `release()` the app must call because "Only a limited number of textures can exist at the same time". [V] `E/electron/shared-texture-handle.md`, `E/electron/offscreen-shared-texture.md`
- Reported pain points: Linux/NVIDIA frames readable before drawn (fixed by making the capturer wait for GPU work, merged for M156); mappable-buffer preference breaking NVIDIA; headless Ozone giving no buffers. [S] cef#4313/PR #4314, #4237, #4356 via summarizing tool and search summary

---

## 4. Other OS precedents, as shapes

- **Android `SurfaceControlViewHost`.** "Utility class for adding a View hierarchy to a SurfaceControl ... The primary usage of this class is to embed a View hierarchy from one process in to another." The embedded side sends a parcelable `SurfacePackage` (a `SurfaceControl`, an accessibility embedded connection, an `InputTransferToken`, a remote interface for configuration, insets and detach); the host attaches it with `SurfaceView#setChildSurfacePackage`. Input goes to the embedded surface "based on the SurfaceControl's placement on-screen"; the host token exists "to allow transferring touch gesture and focus" and "for ANR reporting". [V] `B/os-raw/aosp_scvh.java:46-55`, `:66-123`, `:207-225`, `:294-304`, `:359-367`. Shape C with first-class input, focus, accessibility and resize channels in the package.
- **Windows.** (a) Shared texture: `IDXGIResource1::CreateSharedHandle` gives an NT handle that can be duplicated to another process and opened with `OpenSharedResource1`; named sharing is warned against. [V] `B/os-raw/ms_dxgi_shared.md`. This is shape A; wgpu-hal has `vulkan::Device::texture_from_d3d11_shared_handle` and `dx12::Device::texture_from_raw`. [V] `~reg/wgpu-hal-30.0.2/src/vulkan/device.rs:446-510`, `dx12/device.rs:465`. (b) Composition surface handle: `DCompositionCreateSurfaceHandle` creates a surface "that can be bound to a Microsoft DirectX swap chain ... and associated with a visual"; another party wraps it with `IDCompositionDevice::CreateSurfaceFromHandle` "to use a shared composition surface in a composition tree"; the producer creates a swap chain on it with `CreateSwapChainForCompositionSurfaceHandle`. [V] `B/os-raw/ms_dcomp_handle.md`, `ms_dcomp_fromhandle.md`, `ms_swapchain_handle.md`. Shape C. (c) WebView2 names the trade-off: Windowed hosting gets input, focus and accessibility from the OS; "Visual hosting" means "no spatial inputs ... are sent to the WebView2 control, unless the app manages such input", and the app must handle scale and coordinate transforms. [V] `B/os-raw/ms_wv2_comp.md` (sections "Windowed hosting", "Visual hosting")
- **X11.** Composite: "The rendering of an entire hierarchy of windows is redirected to off-screen storage"; `NameWindowPixmap` names that storage; with manual update "the parent window contents can be completely determined by an external application"; change detection "may be done with the Damage extension"; a third mechanism covers parent-child pointer coordinate transformation. [V] `B/os-raw/composite.txt:40-76` (compositeproto.txt from a GitHub mirror of xorgproto). This is shape A/B for unmodified X clients: the host reads the child's pixmap and still has to redirect input. XEmbed (shape D: reparented child window with a focus/activation message protocol): [M], the spec could not be fetched.

---

## 5. What each mechanism does not solve, and reported pain

| Mechanism | Not solved by the mechanism itself | Pain reported by users (source) |
|---|---|---|
| dmabuf handoff over private IPC | input, IME, focus, accessibility, clipboard, cursor, popups, resize sync, frame pacing, crash detection: all must be designed. Sync is implicit unless fences are carried. Modifier negotiation must be designed or left to luck. | NVIDIA does not attach/wait implicit fences; frames read before drawn [S cef PR #4314]. WPE reports `DRM_FORMAT_MOD_INVALID`, importer guesses linear [V scrying dmabuf.rs:52-56]. wgpu has no safe API and single-plane only in its helper [V]; a wgpu fork for explicit sync exists in the wild [V stardust Cargo.toml]. Direct queue submit beside wgpu is unserialized [V scrying comment]. |
| wl_shm / memfd | same as above, plus a CPU round trip per frame | Qt warns of performance on high-density screens [V] |
| Host as Wayland compositor | accessibility; mapping host IME to text-input; outer-clipboard bridge; cursor mapping; popup placement inside the host scene; crash recovery beyond socket close; macOS | patched smithay fork (emskin) [V]; private protocol extensions frozen as API (Exo) [V]; thousands of lines for one embedded use (wayvr, casilda) [V]; engines differ in which sync protocol they speak [V] |
| IOSurface handoff | everything except pixels; no fence travels with the surface; transport of the Mach right must be arranged | CEF contract forces copy-inside-callback [V]; Electron limits the number of live textures [V]; scrying's WKWebView path instead uses ScreenCaptureKit and needs the Screen Recording permission, with Intel capture still failing its gate [V `E/wgpu-scry/README.md`] |
| CAContext / CALayerHost | private API; host cannot draw above without splitting its scene into layers; input is not routed to the remote process by this alone [M] | used only by engines that own both sides (Chromium, WebKit) [V]; needs a fence port to keep resize in step (`ca_context_fence_mach_port`, "will keep the previous CAContext alive and frozen") [V cr_ca_layer_params.h] |
| ExtensionKit remote view | host cannot draw into the same scene; packaging constraints [M] | not researched |
| CEF OSR accelerated paint | it is a capture, not the presentation path: one copy, pooled handles valid only in the callback [V]; input, IME, cursor, popups go through separate CEF host calls (`PaintElementType` popup is a second paint stream) [V header]; runs in the browser process | Linux needs X11/Wayland Ozone for buffers [S cef#4356]; stale header says Windows-only [V] |
| WebKitGTK-style private IPC | proves the minimal frame protocol (create buffer, frame+damage+fence, frame done, release, destroy) [V]; everything else rides on WebKit's own IPC | not researched |
| SurfaceControlViewHost | host cannot sample the pixels; OS-specific | not researched |
| DComp surface handle / WebView2 visual hosting | host must forward all spatial input and manage scale [V] | DPI and input-queue issues listed for windowed mode [V ms_wv2_comp.md] |
| X11 Composite | input redirection and coordinate transform are separate work [V]; XEmbed focus issues [M] | not researched |

Concerns that no pixel mechanism addresses on either OS, and which therefore belong to the boundary design whichever shape is chosen: accessibility tree bridging, child lifetime and crash recovery, and who owns keyboard focus when the host shows a palette above the region. [reasoning]

---

## 6. Could not verify / could not reach

- `gitlab.gnome.org` (casilda upstream) refused by the proxy; casilda facts come from a GitHub fork.
- `gitlab.freedesktop.org` not attempted; Wayland protocol XML was read from the `wayland-protocols` 0.32.13 crate instead. libwayland's `wayland-client.c` (for `WAYLAND_DISPLAY`/`WAYLAND_SOCKET` handling) returned 404 from the GitHub mirror tried.
- XEmbed specification: no reachable mirror found.
- Apple developer documentation not fetched; Apple facts come from SDK-derived `objc2-*` 0.3.2 bindings and from Chromium/WebKit source. Unverified: `IOSurfaceLookup` behaviour for non-global surfaces; limits of `CARemoteLayerServer/Client`; ExtensionKit packaging constraints; ViewBridge status; how a non-XPC child hands a Mach right to its parent.
- GitHub API access to chromiumembedded/cef and gfx-rs/wgpu was not enabled; the four issue/PR pages were read through the summarizing fetch tool and are marked [S].
- Not examined: cosmic-comp, GStreamer wgpu importers, wlroots' own docs, WebKitGTK's `AcceleratedSurface` web-process side, Chromium's Wayland buffer manager (subsurface use in practice), windowed CEF against a minimal compositor.
- No runtime test of any import path; all cost statements are structural (copies and waits visible in code), none measured.
- The local WebKit checkout is partial (no `UIProcess/gtk`); that file was fetched from GitHub `main` instead.
