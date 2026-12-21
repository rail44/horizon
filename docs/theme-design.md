# Theme Design: Seed, Derivation, and the Preference/Theory Boundary

What a view reads of the theme is in "Surfaces and colors a view reads";
the rest is the scheme's derivation (`crates/horizon-theme`), and in
places names the gpui-era code it was first written against.

## Surfaces and colors a view reads

A view's CSS reads the theme's variables
(`crates/horizon-theme-css/variables.txt`, which says what each is for).
The colors are named for their role, one variable to a role: `--hover`
(under the pointer, a control or a row alike), `--selected` (the one
chosen among several), `--selection` (text selected, a passage marked),
`--band` (a strip set apart), `--code`, `--border` and `--border-subtle`,
`--focus`, and the text colors. The scheme's ladder of surfaces
(`surface_panel`, `surface_raised`, `surface_chrome`, `surface_selected`)
is how those are worked out, and is not itself a variable. `--hover` is
not a step of the ladder but a state of its own (`Scheme::hover`, a step
of 0.12 toward the foreground): it was `surface_raised` (0.34) until the
owner found it too dark across Horizon and picked 0.12 among painted
candidates (2026-12-03).

A surface over what it is in is drawn by what holds it, on the ground
(`--background`) with a line round it:

- the sheet over the workspace and a dialog in a pane are a
  `horizon_components::Dialog`: `--radius-large` corners and
  `--shadow-modal`, what is behind it dimmed (`--text` at 0.12);
- a popup (a menu's items, a select's options, what the pointer
  carries) has the class `horizon_components::FLOATING`:
  `--radius-large` corners and `--shadow-popup`.

What is put in one draws no frame or ground of its own.

A card -- an agent's turn, a message sent to it, a post on the board or
in a wiki thread -- has the classes `horizon_components::CARD` and, when
the owner sent it, `CARD_SENT`: no line round it, a ground of its own
(`--card`, a step toward the text; `--card-sent`, a step toward the
accent), `--radius` corners, `--shadow-card` and `--u8` of room inside.
It is not lined because a line round it, inside a pane's own line, read
as a second frame beside the pane's (owner, 2026-12-04). The owner
compared painted candidates -- a lighter line, a lighter or darker
ground, a ground for the whole column, rounder corners, a band, a shadow
-- and chose a ground with a shadow, on the owner's messages too, with
`--card-sent` set toward the accent so the two are told apart at a
glance; then 8 px inside a card and between a pane's edge and the cards
(the agent view's column) among 16, 12, 8 and 4. The shadow chosen then
was the middle of three strengths; after using it the owner lowered it to
the faintest of them (2026-12-05). `--shadow-card` is the one shadow
whose strength follows the scheme: on a dark ground the light one is not
seen. A thread's card that holds the keys has the accent as a ring round
it.

The pane that has the keys has its line in the accent and `--focus-glow`
out from it: the accent at 60 %, blurred 8 px, with no spread. The line
alone was hard to find, on a high-resolution display above all (owner,
2026-12-05): in the owner's light theme the accent stands 2.16:1 off the
ground, less than the grey line of the other panes (2.78:1), it is the
only thing that differs between them, and it is one display pixel wide at
a fractional scale. Among painted candidates -- a thicker line, a deeper
accent, a band inside the edge, quieter lines round the other panes, the
other panes faded, a mark on the tab's label, glows inside and out -- the
owner chose a glow out from the edge, then its blur among 2 to 24 px,
with the pane's corners as they are: rounded corners, which the glow
follows, looked out of place where a pane meets another.

The theme's own sheet (`horizon_theme_css::CSS`) draws what is written
plainly under a themed root as the components have it: a bare `button`
is a quiet button (`--hover` under the pointer), an `input` or a
`textarea` takes the text's look, `pre` and `code` the `--code` ground.
Each rule is under `:where`, of no weight, so any class of a view's
sheet is over it: a view can draw otherwise, and need not to match.

## Problem

`[theme]` today is ~20 flat role keys plus 16 `[theme.ansi]` slots, every
value hand-picked (the owner's real config is 31 hand-tuned lines). Nothing
guarantees readability: measured against the owner's light scheme,
`text_primary` sits at 5.31:1 against the background (a deliberate,
compliant "soft" choice) while `text_muted` sits at 4.2:1 — just below the
4.5:1 WCAG AA floor — which is the quantitative identity of the reported
"secondary text is too faint" problem. Three of the six configured hues
(green/yellow/cyan) are unreadable as text on that background (2.3–2.6:1)
yet nothing stops UI code from using them as text colors.

Goals, as stated by the owner:

- few configuration items, settable interactively from a "readability"
  standpoint;
- existing scheme ecosystems (base16/base24/tinted-theming) reachable —
  resolved below as a deferred *import* feature, not a native format;
- every view converging on the same look, with colorful expression
  (gpui-component) generated from the configured scheme rather than
  invented per-view.

## Design principle: hue is preference, lightness geometry is theory

OKLCH lets lightness (and chroma) be adjusted while preserving perceived
hue. That separation is the load-bearing idea: **the user owns the scheme's
identity, the system owns its legibility.**

User-specified (preference — theory cannot derive these):

- **`background`** — a direct hex value, the anchor of all derivation,
  never derived. A single color carries the owner's actual preference
  ("a gray with restrained lightness") better than any decomposition into
  polarity/dimming/tint knobs would; polarity is *inferred* from its
  lightness instead of being a separate switch.
- **The hue set** — six ANSI-shaped hues (red, green, yellow, blue,
  magenta, cyan). The scheme's identity; not derivable.
- **The accent designation** — which hue leads the UI. A slot reference
  (e.g. `blue`) or a direct hex (provisional; see open details).
- **The contrast character** — one continuous knob: the target contrast
  ratio for primary text, clamped at the 4.5:1 floor. Physically
  meaningful (the owner's current taste measures 5.3), self-documenting,
  and presets can be layered on later as named values.

Derived (theory — done with confidence, validated by measurement):

- **Polarity** from background lightness.
- **`foreground`**, by default: inherits the background's tint, lightness
  set from the contrast knob. Override allowed (schemes that tint their
  foreground, e.g. Solarized). The owner's `#666666` on `#f6f6f6`
  reproduces under this derivation with no override.
- **The neutral ladder** — panel/raised/selected/chrome surfaces and
  borders, stepped from the background toward the foreground in OKLCH
  with guaranteed perceptual separation. Exact step values are
  implementation-tuned: the owner's config is a *plausibility fixture*
  (orderings, floors, "roughly here") — explicitly **not** golden values,
  per the owner ("the steps were set by feel; don't trust them").
- **Text roles** — primary follows the knob; muted derives from it but is
  floored at 4.5:1 (readable, always); subtle is *decorative by
  definition* — exempt from text floors, guaranteed only to separate from
  surfaces. The primary/muted vs. subtle split makes "should be readable
  but isn't" a reviewable property.
- **State variants** — hover/active/selection backgrounds, focus ring,
  on-accent foreground (generalizing the existing
  `primary_foreground_for`).
- **Semantic colors** (danger/warning/success/info) from the hue set, with
  polarity/contrast snapping (generalizing the existing
  `contrast_safe_default`).
- **ANSI black/white and brights** when unset (light polarity inverts
  black/white as the owner's config already does by hand).

## The terminal-faithful / UI-snap seam

The terminal palette is emitted **verbatim** from the user's hue values —
ANSI slot semantics belong to the programs running in the terminal, and
auto-adjusting them is invasive. When the *UI* borrows the same hues (e.g.
success-colored text in the agent pane, the chip tones in
`horizon-theme-css`), the borrowed color is **contrast-snapped**: hue
preserved, lightness adjusted to meet the text floor for the surface it
sits on. One hue set, two projections.

## Deferred / out of scope

- **base16/base24 import** — handled as a *converter* that writes a
  `[theme]` config, not as a natively-loaded runtime format. Keeping the
  hue slots ANSI-shaped costs nothing now and makes the eventual shim the
  mapping already printed in the base16 spec itself (base08→red,
  base0B→green, base0A→yellow, base0D→blue, base0E→magenta, base0C→cyan,
  base00≈bg, base05≈fg). Deliberately postponed by the owner.
- **Interactive tuning UI** — the seed model defines what such a surface
  would edit (background picker, hue pickers, one contrast slider). The
  in-flight `color-picker` worktree branch predates this design (manual
  12-color palette); reconcile at its integration.
- **Syntax-highlighting token tree** (tinted8's `syntax.*` analog) — not
  addressed here.
- Theme-registry/theme-JSON machinery remains unused; Horizon keeps
  emitting its own scheme as CSS variables (`horizon-theme-css`'s
  `Theme::variables`).

**Split-divider line kept as-is (owner, 2026-07-16).** In the gpui era,
the resting 1px divider inside the split gutter was painted by
gpui-component's private `ResizeHandle` from the shared `border` token;
no builder API or dedicated token existed (verified at the pinned rev and
upstream main), so removing it would have needed an overlay hack, a local
fork, or an owned resizable component. The owner chose to keep the line.

**Config surface narrowed to the seed -- DECIDED (owner, 2026-07-16),
retiring the role-key override layer.** The "Layering and compatibility"
section above described the role layer (the ~20 flat `[theme]` keys) as
kept "now an override layer" on top of the seed, with backward
compatibility as the explicit reason: "every existing role key remains
authoritative when set, so the owner's current 31-line config keeps
working unchanged." The owner's real config had already moved off that
31-line form the same day the seed shipped (2026-07-15) and never looked
back, making the override layer's back-compat case moot in practice
before this decision even landed -- see `owner_seeded_light_scheme` in
`src/theme.rs`'s tests, which mirrors the owner's actual, current config
exactly (seed-only) and was already the primary fixture for every test
added after 2026-07-15. This decision makes that the ONLY form: the
official `[theme]` surface is now exactly the seed --
`surface_base`/`accent`/`text_contrast` plus the six `[theme.ansi]` hue
slots, nothing else. Every one of the ~20 role keys this doc's "Layering
and compatibility" section listed as the override layer
(`text_primary`/`text_muted`/`text_subtle`, `danger`/`warning`/`success`/
`info`, `surface_panel`/`surface_raised`/`surface_chrome`/
`surface_selected`, `border_default`/`border_subtle`,
`diff_added_surface`/`diff_added_text`/`diff_removed_surface`/
`diff_removed_text`, `terminal_foreground`/`terminal_background`/
`terminal_cursor`) stops being recognized -- `scheme_from` no longer reads
any of them, full stop, seeded or not. `[theme.ansi]`'s ten non-hue slots
(`black`/`white`/`bright_black`...`bright_white`) are likewise
derived-only now; only the six normal hue slots (the seed's own hue set)
stay configurable. `cursor_accent` -- documented but never wired to begin
with -- disappears from the docs entirely rather than sticking around as
a no-op key.

The back-compat contract this retires is explicit: setting one of these
keys used to pass its value straight through, unconditionally (the
"the seed only fills gaps" rule, and the now-deleted
`a_config_that_sets_every_role_key_resolves_byte_identical_regardless_
of_the_seed` test that pinned it byte-for-byte). It no longer does.
Concretely, this closes the "just override `text_muted`" escape hatch the
owner had used in the pre-seed 31-line config and could in principle have
kept reaching for on the seed path too: dissatisfaction with a derived
value from here on is addressed by tuning the *derivation* (the seed
inputs, or the constants/formulas in `src/theme.rs` -- `SURFACE_PANEL_STEP`,
`BORDER_STEP`, `TEXT_MUTED_CONTRAST_FRACTION`, and so on) or by revisiting
this decision itself, never by reaching for a per-role key again. The
owner made this call knowingly, trading the override layer's flexibility
for a config surface small enough to eventually expose as a handful of
sliders in the interactive settings view floated in "Deferred / out of
scope" below -- a ~20-key override layer sitting alongside the seed would
have complicated that surface for comparatively little ongoing benefit,
since the owner's own usage had already converged on seed-only.

A config that still sets one of the retired keys does not fail or crash:
the entry is ignored, resolving that one role through the derivation
exactly as if the key had never been set. From 2026-07-16 through
2026-08-03, `theme_color_warnings` (`src/theme/warnings.rs`) classified a
retired `[theme]` key as a distinct case from a genuinely-unrecognized
one -- a "no longer configurable; derived from the seed since 2026-07-16"
message on stderr, naming the ten now-dead `RawThemeAnsiConfig` fields
`theme_ansi_warnings` kept parsed purely to support the equivalent
`[theme.ansi]` case. The compat sweep (owner decision 2026-08-03, this
project carries no retired-key compatibility warnings by default) retired
that distinct message: a retired `[theme]` key now gets the same
"unrecognized key" warning a typo would, and the ten dead
`RawThemeAnsiConfig` fields are gone, so a retired `[theme.ansi]` slot is
silently ignored with no warning at all (that section has no
unrecognized-key detection to fall back to). `RawThemeConfig`'s flattened
`colors: HashMap<String, String>` is otherwise unchanged -- the loader
still accepts arbitrary `[theme]` keys, only recognition and derivation
in `scheme.rs` care about them.

The ten derived `[theme.ansi]` slots deserve one more note: the owner's
own historical preference of setting every `bright_*` slot equal to its
normal counterpart (rather than a distinctly brighter tint) is, as of this
decision, no longer expressible as a per-slot equality override --
`bright_*` now always applies `BRIGHT_HUE_EMPHASIS_DELTA`'s fixed lightness
push. Reconciling that preference (if it still holds) is explicitly
deferred to the same future interactive settings view mentioned above and
in "Deferred / out of scope" below, alongside the still-open brights
verdict from the 2026-07-15 contrast audit -- not reopened piecemeal here.

**No separate path for a config without a seed -- DECIDED (owner,
2026-12-04).** Until then a config that set no part of the seed resolved
every role through the built-in scheme's literal colors and blends (the
"zero-config" path below), and only a config that set some part of the
seed was derived. Roles added after the seed (`surface_chrome`,
`surface_raised`, `hover`) had no literal of their own there and resolved
to `background`, so with no `[theme]` written a hovered row did not show.
Now every config is derived, each part of the seed falling back to its
built-in value: a config with no `[theme]` derives from the built-in seed
like any other. The built-in dark scheme's look moves by the derivation's
small distance from the old literals (`foreground` `#e9ecf2` becomes
`#eaedf4`), and its neutral surfaces and border take the ladder's steps.
Mentions of the zero-config path below are history.

## Provisional details (settle at implementation or through dogfooding)

The owner approved the decisions above while noting they may be revisited
as operational feel accumulates. In addition, the following were chosen by
default rather than discussed, and are explicitly open:

- **TOML shape of the seed** — **Settled 2026-07-15 (slice B1
  implementation).** The leading candidate was adopted as-is: the six
  `[theme.ansi]` hue slots double as the seed's hue set (no new keys),
  and `surface_base` (the *existing* key — explicitly not a new
  `background` key) is the anchor. `accent` (existing `[theme]` key) was
  extended to accept a slot name (`"red"`/`"green"`/`"yellow"`/`"blue"`/
  `"magenta"`/`"cyan"`) in addition to a hex value; a slot name resolves
  to that `[theme.ansi]` slot's already-resolved value, then every
  downstream accent derivation is identical regardless of spelling (no
  special casing). See `crates/horizon-config/src/lib.rs`'s
  `RawThemeConfig`, `src/theme.rs`'s `SeedHues`/`resolve_accent`.
- **Knob name and default** — **Settled 2026-07-15.** The new `[theme]`
  key is `text_contrast`: a number, clamped to `[4.5, 21.0]`, default
  `15` (the built-in dark scheme's measured fg/bg ratio, 15.01 — chosen
  so the default appearance is unchanged; the owner's own measured 5.3
  was the *reference point* considered, but it's their deliberate override
  on the *light* scheme, not the built-in dark scheme's own ratio the
  zero-config default needs to reproduce). Deserialized leniently
  (`crates/horizon-config`'s `deserialize_lenient_f64`) so an unparsable
  value drops to the default silently, matching `[theme]`'s existing
  per-key policy for hex-string roles, rather than failing the whole
  config file's parse the way a plain typed field would.
- **Brights derivation** — **Settled 2026-07-15, explicitly still
  dogfooding-tunable** (this was the most feel-sensitive call in the
  slice; expect it to move), plus the closely-related `black`/`white`
  rule it builds on. `black`/`white` are role-based, not lightness-picked:
  `black` ← the resolved background, `white` ← the resolved foreground,
  on both polarities — base16's own ANSI-0 convention (ANSI 0 = base00 =
  the default background regardless of polarity), and what both reference
  fixtures show (the built-in dark scheme's `black`/`white` sit in the
  `background`/`foreground` *family* respectively; the owner's light
  scheme sets `black` to their light background color and `white` to their
  dark foreground color — the opposite pairing a lightness pick would
  produce). "Light polarity inverts black/white" describes what happens
  to these two *values* once background/foreground themselves flip
  polarity, not a swap of which role gets which endpoint. `bright_black`
  is `text_subtle` — both reference fixtures agree on this exactly (the
  built-in's `bright_black` equals `TEXT_SUBTLE_DEFAULT`; the owner's own
  `bright_black` equals their `text_subtle`) — it's the terminal's
  de-emphasis gray (dimmed `ls` entries, shell autosuggestions), not a
  further push off `black`, which would risk landing back on the
  background it needs to stand out from. `bright_white` and the six
  colored `bright_*` hues *do* share one mechanism: an OKLCH lightness
  delta (`src/theme.rs`'s `BRIGHT_HUE_EMPHASIS_DELTA`, `0.1`) applied to
  the resolved *normal* color (`foreground` for `bright_white`, the
  matching hue for the rest), in the foreground's own direction (dark
  background: lighter; light background: darker), chroma and hue held
  fixed. As before, an explicit `[theme.ansi]` override (bright or
  normal, including `black`/`white` themselves) always wins regardless —
  the owner's own "bright = normal" config keeps working unchanged.
- **Semantic-color ↔ hue default mapping** — **Settled 2026-07-15,
  unsurprising:** `danger` ← `red`, `warning` ← `yellow`, `success` ←
  `green`, `info` ← `blue` (the same pairing the built-in constants
  already implied numerically — this design doc's own Evidence table
  measured them off the same hex values). Each candidate is
  contrast-snapped against the background exactly as the pre-existing
  `contrast_safe_default` already did, generalized to read the resolved
  (possibly user-overridden) hue instead of a fixed constant.
- **Accent-as-hex** — **Settled 2026-07-15 as "unchanged, not extended,"
  revised 2026-07-15 twice (two follow-up dogfooding passes, same day).**
  Slice B1 didn't add any new hover/active derivation keyed off accent:
  `surface_selected` (previously a `background`-toward-`accent` blend
  when unset) moved to the neutral ladder (background-toward-foreground,
  alongside `surface_panel`/`surface_raised`/`surface_chrome`/borders)
  instead — which, in dogfooding, made list selection read as flat gray
  on the seeded path, losing the accent-tinted character the
  zero-config formula (`LIST_ACTIVE_BLEND_RATIO`) always had. First
  revision: reverted for `surface_selected` specifically, seeded path
  only, blending `seed_background` toward `accent` again — but at a
  *different*, larger ratio than `LIST_ACTIVE_BLEND_RATIO`, reasoning
  (wrongly) from the pre-clamp role value alone. Second revision, a
  parallel audit of the then-vendored gpui-component (rev
  `0775df394083c1ed74f36f846b78868d1267398f`,
  `crates/ui/src/theme/schema.rs`'s `clamp_alpha`) found the real bug:
  `Theme::apply_config` unconditionally clamps `list.active.background`'s
  alpha to 0.2, even for a fully opaque hex, so whatever hex Horizon
  projected there was *always* composited on screen at only 20% of its own
  distance from the row's base background — a pre-existing rendering gap
  affecting every scheme, including the built-in zero-config one, not
  something either B1 or the first revision introduced. `surface_selected`
  kept its ORIGINAL meaning (the pre-B1, pre-clamp-bug-discovery role):
  the *intended, on-screen* selected-row color, a `background`-toward-
  `accent` blend at `LIST_ACTIVE_BLEND_RATIO` on BOTH the zero-config and
  seeded paths (one constant, only the background anchor differs) —
  restoring `LIST_ACTIVE_BLEND_RATIO` as the single source of truth for
  "how strong should this tint be," per the coordinator's review. In the
  gpui era the fix lived in the *projection*:
  `gpui_component_theme_config` projected `scheme.surface_selected` to
  `list.active.background` through `invert_list_active_clamp`
  (`src/theme.rs`), pre-compensating by exaggerating the deviation from
  `background` by gpui-component's own clamp factor inverted (`1 / 0.2`,
  clamped per channel to `0..=255`), so that after gpui-component's own
  clamp composited it back down, the on-screen result equalled
  `surface_selected` again whenever that was reachable (roughly
  `background` scaled by up to 5x toward `0`/`255` per channel — a
  `surface_selected` far outside that, e.g. the owner's old explicit
  `#a6a6a6` override against their `#f6f6f6` background, landed at the
  nearest reachable composite instead, ≈`#c5c5c5` on their scheme, not
  the literal configured hex). Every *other* neutral-ladder role
  (`surface_panel`/`surface_raised`/`surface_chrome`/`border`) was
  unaffected and still steps toward `foreground`, not `accent` — this is
  a `surface_selected`-only exception, not a reopening of the general
  "hue is preference, lightness geometry is theory" principle, and it
  didn't touch any other gpui-component field's own clamp (`selection`'s
  0.3 ceiling, wired in the very next item below, was left alone — its
  configured alpha byte already sat at that ceiling by design, nothing
  to invert). The composite (not the pre-clamp role value) was what got
  checked against the "clearly visible" OKLab-lightness-separation floor
  and the WCAG 4.5:1 text floor on the owner's real (dark-blue-accent,
  light-background) fixture, plus a dedicated round-trip test — all
  asserted, not assumed, in the tests of the time. Today the scheme is
  emitted as CSS variables (`horizon-theme-css`'s `Theme::variables`):
  `surface_selected` is `--selected` as its opaque hex, with no toolkit
  alpha clamp to compensate for, and `accent` is `--accent`, `--on-accent`
  and the chip tones.

## Evidence (2026-07-15, measured on the owner's real scheme)

Background `#f6f6f6`; WCAG contrast ratios:

| color | ratio | reading |
|---|---|---|
| text_primary `#666666` | 5.31:1 | just above the 4.5 floor — deliberate softness |
| text_muted `#767676` | 4.20:1 | just **below** the floor — the faint-text problem |
| text_subtle `#a6a6a6` | 2.25:1 | decorative range |
| blue `#0048b3` / red `#b03b4c` / magenta `#643bb0` | 7.5 / 5.4 / 7.0 | readable as text |
| green `#00b312` / yellow `#87b03b` / cyan `#3bb09e` | 2.6 / 2.3 / 2.5 | not readable as text on this bg |

Neutral ladder in OKLab lightness: bg 0.97 → panel 0.83 → selected/border
0.73 → muted 0.57 → fg 0.51 (monotonic, unevenly stepped by feel).

## External references

- base16/base24 styling and the common scheme format:
  https://github.com/tinted-theming/home
- tinted8 (beta; ANSI-8 seed + normative derivation + semantic tokens —
  closest prior art): https://github.com/tinted-theming/home/blob/main/specs/tinted8/styling.md
- Radix Colors 12-step role table (contrast-targeted scale roles):
  https://www.radix-ui.com/colors/docs/palette-composition/understanding-the-scale
- gpui-component (the toolkit Horizon drew with before Blitz) theme
  surface: `ThemeColor` (141 fields, all optional with fallback cascade),
  `Colorize` (incl. `mix_oklab`).
