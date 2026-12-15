# Standard interfaces at the extension boundary

Status: proposed, not decided; for the board. Nothing of it is built.

## Why

An extension reaches two capabilities that WASI has interfaces for
through interfaces of `horizon:ui` instead: `network.fetch`, where WASI
has `wasi:http`, and `finder`'s `list-files` and `read-file`, where it
has `wasi:filesystem`. Each takes its own shape because the authority
behind it is written into the shape: `fetch` is a GET of a URL so that
the shell can ask its person for each host, a redirect's too
([the boundary](extension-boundary-design.md), "What an extension
reaches outside, and who permits it"); `finder` names a session so that
what is read stays under the directory the shell started it in, within
the shell's limits.

Every extension is this repository's today, and where extensions that
are not its own are to live is open
([the boundary](extension-boundary-design.md)). A shape changed now is
changed in this repository alone; one changed after extensions from
elsewhere import it is a break of theirs.

## The rule proposed

- **Where WASI has an interface for a capability, an extension imports
  that interface.** `horizon:ui` keeps what WASI has none for: the page
  (`document`, `events`), panes, sessions, the workspace, keys, settings,
  the theme, `process` (WASI starts no process), `files.changes` and
  `files.set-executable` (`wasi:filesystem` watches no file and sets no
  mode).
- **Authority stays behind the interface.** The manifest's `access`, its
  person's permits, a session's directory and the shell's limits are
  what the standard interface's implementation checks, as `network.fetch`
  checks them now. What an extension writes does not change with them.

## Composed as it is loaded

What implements a standard interface over `horizon:ui` is an adapter, a
component of the shell's own, which exports the standard interface and
imports the `horizon:ui` interfaces it is carried out with. The shell
composes it into an extension as it loads it:

- **An extension is built as it is now** (`scripts/extensions.sh build`,
  or `cargo build --target wasm32-wasip2`). The component built imports
  the standard interface, so the boundary in the binary is the standard
  one.
- **The adapters are built with the extensions** by
  `scripts/extensions.sh` and read from where the extensions are
  (`extension::own`). They are not extensions: they have no manifest.
- **Loading.** The manifest is read from the extension's own bytes, as
  now (`extension::manifest_in`). Where the component imports an
  interface an adapter exports, the shell plugs the adapter's exports
  into those imports (`wac_graph::plug`), encodes the composition, and
  compiles that in place of the extension's file
  (`plugin_host::driving`, before `Component::from_file`).
- **One composition for each extension**, the extension and its
  adapters. It is one component, instantiated in the extension's one
  store, as now: a trap in an adapter ends the extension's instance and
  no other's.
- An adapter put in place of another, or the interface implemented by
  the shell itself in its stead, changes no extension's binary.

## First: `wasi:http` over `network.fetch`

`wasi:http@0.3.0` sends a request with `client.send`, an `async func`
whose response's body is a `stream<u8>`: the shape of `network.fetch`,
an `async func` that gives a `stream<u8>`, with no `wasi:io` between.

`finder` comes after. `std::fs` on `wasm32-wasip2` is WASI 0.2's
`wasi:filesystem`, whose file streams are `wasi:io`'s resources: an
adapter of it replaces `wasi:io` for the whole extension, its standard
output and its other files with it. An adapter of `wasi:filesystem@0.3.0`
does not reach `std::fs` on that target.

The adapter (`adapters/wasi-http`) exports `wasi:http/types@0.3.0` and
`wasi:http/client@0.3.0` and imports `horizon:ui/network`:

- A GET of an `https` URL is `network.fetch` of it. Any other method is
  `HTTP-request-method-invalid`, the request's headers and body are not
  sent, and a host refused is `HTTP-request-denied`.
- The response's status and headers are those of the answer
  `network.fetch` got. `network.fetch` tells neither today
  (`src/fetch.rs` has both): it is to give them beside the body, so that
  the adapter makes up neither.
- A redirect is followed by the shell, as now, each host it goes to
  asked for: the response is the one at the end of the redirects.

## Steps

0. **wac-graph reads what this repository builds.** `wac-graph` 0.12.1
   parses with `wasmparser` 0.258, older than the 0.264 in `Cargo.lock`;
   the extensions are components the toolchain's `wasm-component-ld`
   encodes, with `async` functions and streams. The agent extension
   plugged with a trivial adapter is to be composed, compiled and run by
   wasmtime 51. Where it is not, this design waits on a `wac-graph` that
   is.
1. `network.fetch` gives the response's status and headers.
2. The adapter, built by `scripts/extensions.sh`.
3. The shell composes it as it loads an extension.
4. The fixture extension's fetch (`plugins/fixture/src/views.rs`) goes
   through `wasi:http`, tested by `tests/extension.rs`; then the agent's
   `download` (`plugins/agent/src/registry.rs`).
5. The adapter weighed against the shell implementing
   `wasi:http@0.3.0` itself (`wasmtime-wasi-http` 51 has it), with the
   permits checked where it sends: what of HTTP each gives an extension
   (methods, headers, bodies sent), and what each adds to the shell.

## Open

- How an extension's code calls `wasi:http`: bindings `horizon-ui`
  generates, or a crate of its own.
- Whether `uses` names a standard interface. WASI 0.2 is given to every
  extension unnamed today; `access(fetch = ...)` already says what it
  fetches from.
- Whether `horizon:ui/network` stays for an extension to import once
  `wasi:http` is there.
