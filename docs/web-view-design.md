# A web page in a pane

Status: built, and not among the extensions Horizon comes with. What was
surveyed and measured is in `research/web-view-*-2026-12-*.md`.

The web extension (`plugins/web`) shows a page at an address. It is for
reading pages beside the terminals and the agents; a browser for every
site it is not ("What a page does not have", below).

## The shape

- **A program of its own draws the page.** `horizon-web-engine`
  (`plugins/web/engine`) holds the page as a Blitz document, unchanged
  upstream Blitz at a pinned revision, and runs its scripts with
  upstream's `blitz-vibey-script`. It opens no window and draws no pixel.
- **What it sends is draw commands**, anyrender's, which the host puts in
  the scene of its own window (`src/drawing.rs`). The page is in the
  window's picture like any element: clipped, layered and scaled with it,
  with no surface of its own to place over it.
- **The page's style, layout and scripts stay out of Horizon's process.**
  A heavy page is slow in its pane, and one that brings Blitz down ends
  its program: the pane says so, and the rest goes on.
- **The extension holds what is an extension's**: which program is
  started, the address, the title, and the URL the pane keeps. Neither the
  pictures nor the input go through its wasm.

`horizon:ui/drawing` is where the extension ties the process to an
element. It is for this extension alone. The host and the program are
built together, from the same `horizon-drawing`, anyrender and peniko, and
nothing that crosses says which version it is of; with one of them stale,
build both again.

## What crosses

Over the program's standard input and output, each message `postcard`'s
after its length (`crates/horizon-drawing`):

- **To the host**: each font and image once, whole, and after it the
  pictures, which name it by its number; the pointer's shape; where text
  is being edited; text for the clipboard, and that its text is wanted.
  The images are let go of with the page they were on, and the fonts are
  kept. An image too large for a message (256 MiB, as its pixels) is left
  out of the picture.
- **To the program**: the element's size and scale; the pointer, the
  wheel, the keys, the input method and the clipboard's text; and that a
  picture has been painted.

A picture is the whole of what is seen, in place of the last. **The next
is sent once the last has been painted.** So none is left to be read that
a newer one replaces, a page that moves goes at the pace the host paints,
and one in a tab that is not shown is not drawn. Its events, its layout
and its scripts' timers go on meanwhile.

The commands are anyrender's own types. Three of them are given a form for
`serde` (`src/commands.rs` there), since anyrender's leaves a field out
where it is what it is by default, which a format that goes by order
cannot read back.

The input method is on while the focus is in a field of the page. A key
Horizon itself has a use for (a chord of the workspace's) is Horizon's
before it is the page's.

## What a page reaches

- `fetch()` reads the page's own origin alone, also after a redirect. The
  program sees no response's headers, where another origin would say that
  it may be read; unchecked, a page could read a server only this machine
  reaches.
- Scripts, and what they import, come from anywhere.
- A file of the machine's (`file:`) is for a page that is one itself. A
  page from elsewhere neither uses one nor leads to one; typed as the
  address, it is opened.
- The program is not told where Horizon is commanded (`HORIZON_SOCKET`).
  That is not containment: it runs as its person, with their files and
  network, and the socket's usual place is known. It has no sandbox.

## What a page waits for

The page is shown as its markup has it until the scripts it names have
come, `async` ones too, and then they are run. One that has not come in
10 s is done without. `blitz-vibey-script` has `fetch()` and `import`
answered at once, so the page stands still while one is under way, for 5 s
at most. A script that never ends holds its page for good: only closing
the pane ends it.

## What a page does not have

- What `blitz-vibey-script` lacks: among it custom elements,
  `MutationObserver`, import maps and `XMLHttpRequest`. A page that builds
  itself with those is shown as far as its markup goes; the rest of a long
  diff on GitHub does not come.
- A script that leads elsewhere: `location` takes another address and the
  page stays. Links and forms lead on.
- The encoding its server names. A page is read in what its byte order
  mark or its `<meta>` says, else in UTF-8; a frame in it, in UTF-8.
- Cookies that are kept, and so a page behind a login.
- Back and forward, search in the page, a `<select>`'s list, a context
  menu of the page's.
- Filters, patterns and textures of the renderer's: they are left out of
  the picture.

It has not been run on macOS.

## Showing one

Build both, and name the extension in the configuration:

```sh
./scripts/extensions.sh build
./scripts/web-engine.sh build --release
```

```toml
extensions = ["<repository>/target/wasm32-wasip3/debug/horizon_web_plugin.wasm"]

[extension.web]
program = ["<repository>/plugins/web/engine/target/release/horizon-web-engine"]
```

`horizon new web <url>` then opens a pane, and its person is asked to
permit the program.
