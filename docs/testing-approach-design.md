# Testing Approach Design

Scope: how Horizon's tests are written so that the suite stays readable
and a change of the specification is a change in few places. It covers
what kind of test each shape of code gets, how existing tests are
replaced by those, and the first crate it is tried on. The tools'
facts below were read from their own documentation on 2026-11-28.

## 0. Where the suite is

About 2,170 `#[test]`/`#[tokio::test]` functions (1,957 under
`crates/`, 212 in the root package, none in `plugins/`), counted by
grep on 2026-11-28. Nearly all are example tests: one starting state,
one operation, the expected result. The workspace has no
property-based, snapshot, coverage or mutation tooling.

An example test writes a fact of the specification together with one
starting state. A fact that holds from many starting states — closing
a pane detaches its session, say — is written again in every test that
starts somewhere else. Two costs follow from that one shape:

- what the suite checks can only be learned by reading all of it
  (`crates/horizon-workspace` alone has 203 tests);
- a changed fact is edited in every test that wrote it, and a test
  nobody edited keeps checking the old one.

## 1. One fact, one place

A fact of the specification is written in one place of the test code.
Which place depends on the shape of the code under test (§2); what
varies across starting states and inputs is generated rather than
listed. A change of the specification is then an edit of that place,
and the place itself says what is checked.

## 2. By the shape of the code under test

### 2.1 State transitions: a Quint model, replayed by quint-connect

Code that is a state and the operations on it is specified once as a
Quint model; `quint-connect` (crates.io `quint-connect`, 0.1.2,
Apache-2.0) generates traces from the model and replays them against
the Rust code, comparing the states after every step.

- `#[quint_run(spec = "…")]` simulates the model (`max_samples`
  traces, 100 by default; `max_steps`; `seed`), and
  `#[quint_test(spec, test)]` replays the runs of one Quint test. Each
  annotates a function returning a `Driver`.
- The `Driver` maps each Quint action to the Rust operation
  (`switch!`, with the action's nondeterministic picks as arguments),
  and `State::from_driver` reads the Rust state into a type deserialized
  from the trace (serde over ITF); `Config::state` narrows the compared
  state to a path in the model.
- The seed is random unless the attribute fixes one. A failure prints
  only the seed and `State invariant failed`; the states' diff and the
  steps are printed with `QUINT_VERBOSE=1`, and the seed is replayed
  with `QUINT_SEED=…`. quint-connect reads both with `option_env!`, so
  they take effect when the test is built, not when it runs.
- `switch!` expands only as the tail of a function: as an expression
  followed by `?` it does not compile (an attribute on an expression).
  One Driver replays every trace, so `init` must reset all of it.
- It needs the `quint` CLI on `PATH` (an npm package), a machine-level
  install like Zig and DuckDB, required of the machine that runs the
  gate; `AGENTS.md`'s build setup says how. Its default simulator
  backend (`rust`) downloads an evaluator into `~/.quint` on its first
  run. Whether async code is supported is not documented.

The model is the readable statement of what the crate guarantees, in a
language apart from the implementation's types. A fact that changes is
an action or an invariant of the model; the `Driver` changes only when
an operation's Rust signature does.

Candidates, in order:

1. `crates/horizon-workspace`: `Workspace` — tab groups, the pane tree,
   sessions and attachments, focus, the workspace-mode cursor; the
   operations of `operations.rs`, `reorder.rs`, `mode.rs`, `layout.rs`.
   `persistence/validation.rs`'s `validate()` already checks the
   invariants a model would state, and `commands.rs`'s
   `command_enabled` is a predicate over the same state.
2. `crates/horizon-session-model`: `AgentModel::apply(AgentEvent)` --
   written as properties instead (§6).
3. `crates/horizon-agent-host`: `hub/mapping.rs`'s `Mapper::map` --
   written as properties instead, through the client's fold (§7).
4. `crates/horizon-board`: `model.rs`'s `fold` -- with `tree_order`,
   written as properties instead (§8).
5. `crates/horizon-terminal-core`: `session_loop.rs`'s `Stream` -- its
   time passed in, written as properties instead (§9).

### 2.2 Pure functions with an invariant: property tests

A function whose specification is an invariant over its inputs
(`horizon-board`'s `rank::between`, `horizon-terminal-core`'s
`OscNotificationScanner`, whose output must not depend on how its input
is chunked, the glyph geometry of `horizon-shell-runtime`'s
`terminal_glyphs.rs`) is tested by the invariant over generated inputs,
not by a list of examples.

The library is ephyra (owner decision 2026-11-29, from the comparisons
of §4.2 and §4.3). proptest caught as many mutants on the same targets;
ephyra was chosen for what helps whoever writes the properties, mostly
agents here:

- a generator is `#[derive(ephyra::Arbitrary)]` on a type, or built
  from `ephyra::gens`, and then shrinks; a generator written as a plain
  `Fn(&mut Source) -> T`, or put through `map`, does not;
- `ephyra check` runs a generator marked
  `#[ephyra::generator(predicate)]` and fails when it gives a value the
  predicate refuses, so a broken generator is not mistaken for broken
  code;
- with its coverage on, a run warns when coverage stops growing
  (`coverage_plateau`) and a failure ranks the functions it suspects.

Its tests run in the gate as plain tests. Its coverage is used by hand
while a property is written: `--features ephyra/coverage`,
`RUSTFLAGS="-C instrument-coverage"`, `EPHYRA_COVERAGE_FILTER=<module
path>`, in a target directory of its own built with `KACHE_DISABLED=1`
(§4.3 says why). ephyra is 0.0.1 and its API is not frozen: its version
is kept as it is, and the properties are mended when it is raised.

A failing input is kept in the crate's `.ephyra/regressions/` and
replayed first on every later run. That directory is committed, as
ephyra's own documentation says to (`src/regressions.rs`: "Commit the
directory to keep that guarantee for the whole team"; owner decision
2026-12-01). An entry whose generator has changed is skipped with a
warning, not failed, so one is deleted when its generator changes. The
rest of `.ephyra/` (observation traces, coverage targets) is written
only when asked for and is not committed.

### 2.3 Views and processes: scenarios over shared harness

The root package's tests that build a view or the shell into a
document, and the tests over real daemons, stay scenario tests. Two
things keep a change of them in one place:

- they drive the shell through its commands and the document's own
  input events, not through the views' internals;
- what drives a page lives once, in `horizon_ui::testing` beside the
  mouse it already held (owner decision 2026-12-02, rather than
  `tests/support/`, so the components' and the extensions' tests can
  use it too): a key pressed as a keyboard presses it (a character key
  types its character, a capital and a sign a US keyboard shifts with
  Shift), and a wait that settles the page until what is expected, or
  fails after 20 s saying what is shown. A test's opened view
  implements `Driven` (its `App`, and what it shows when that is not the
  page's words) and has `until`, `key`, `key_with`, `character`,
  `type_text` and `text_of`; what opening a view takes stays each
  file's own `Opened` and `open`;
- an element's box and its middle, the wheel turned at a point, text an
  input method commits, and `Driven::settle` are `horizon_ui::testing`'s
  too; the shell opened on a page of a size, its terminals on PTYs, is
  the root package's tests' `support::open_shell`, and what a test of
  the whole shell reads of it and asks of it (its model, a command
  line's request answered once an extension has answered, the chord of
  workspace mode) is `support::OnTheShell`, which a file's `Opened`
  implements by its shell (2026-12-04: the shell opened was written out
  in ten files before, the box in seven, the commit in five, the model
  in five, the answered request in four, the wheel and the chord in
  three each);
- a page painted into pixels is `horizon_ui::testing::paint` (on the
  CPU; `paint_with` takes a renderer, one on the GPU where a test is
  about what the window paints there, and `paint_on` one kept across
  paints), at the document's viewport, as a `Picture` read by its pixels
  or written as a PPM for a person. It is behind `horizon-ui`'s `paint`
  feature, which the tests' dependencies turn on, so nothing that ships
  takes the renderer (owner decision 2026-12-02).

A test holds one fact, with the steps that fact needs and no others
(owner decision 2026-12-04): a long scenario is split into a test for
each fact it holds, the steps that make a fact's start shared as a
function. A fact that is about an order of steps keeps that order, in
its own test. Splitting keeps every check, so it needs no cargo-mutants
run; where two of the tests a split makes are the same steps and the
same checks, one is kept, as two such tests detect the same.

Before (2026-12-02), 14 files had their own wait, 10 their own key, in
11 and 8 ways: 10 s or 20 s, the effects run or not, the condition read
before or after settling, a character key with its character or
without. Moving them, a test of the control plane failed once every
wait ran the page's effects: closing a pane with `x` did not close it.
That was the shell's own fault, which the workspace's tests, running the
effects only where they waited on a read, had kept from showing (§11);
mended, every view's tests settle the same.

## 3. Replacing tests: cargo-mutants as the check

An example test is deleted once what replaces it detects at least what
it detected. cargo-mutants measures that: it replaces function bodies
and other code with plausible wrong values and reports each replacement
no test caught (`missed.txt` in `mutants.out/`).

For a crate being moved to §2's tests:

1. run `cargo mutants -p <crate> --test-tool nextest` and keep
   `missed.txt`;
2. add the model or properties;
3. delete the example tests they cover;
4. run it again: the missed set must not grow. A mutant that is new to
   it shows a fact the deleted tests checked and the replacement does
   not.

Facts that bear on it:

- by default a mutant runs only the tests of the package it is in
  (`--test-package`, `--test-workspace` widen it), so a crate also
  exercised by the root package's tests needs them named;
- it stops at the first failing test and does not record which test
  caught a mutant. Arguments after `--` (or `--cargo-test-arg`) reach
  nextest, so `--no-fail-fast` and reading the logs would give a
  test-by-mutant table; this is not a documented feature and is untried;
- `#[mutants::skip]` and `exclude_re` in `.cargo/mutants.toml` leave
  code out; `--in-diff` limits a run to a diff's lines;
- the machine has 27.0.0; the latest release is 27.1.0 (2026-06-02).

## 4. First crate: `horizon-workspace`

The approach is tried on `crates/horizon-workspace` before it is used
anywhere else, measured before and after:

- the number of tests and lines of test code;
- the missed mutants (§3);
- for one change of the specification, chosen before starting, the
  number of places edited.

Steps:

1. Baseline: the three measures on the crate as it is.
2. The property-test comparison of §2.2 on one small pure target, with
   both libraries; the choice is made from it (done: §4.2, §4.3).
3. A Quint model of `Workspace` and its `Driver`, starting from the
   operations behind the `close_*`, `terminate_session_*` and
   `activate_*` tests of `src/tests.rs` (done: §4.4), grown before any
   replacement (done: §4.5).
4. Replacement of the example tests the model covers, by §3 (done:
   §4.6).
5. The measures again, and the specification change of step 1 made on
   the new tests (done: §4.6).

### 4.1 Baseline (2026-11-29)

- Tests: 203; test code about 4,700 lines (`src/tests.rs`,
  `src/tests/`, and the crate's inline `mod tests`), beside about 5,400
  lines of the rest.
- Mutants (`cargo mutants -p horizon-workspace --test-tool nextest`,
  the crate's own tests only): 814 in all; 595 caught, 125 missed, 89
  unviable, 5 timeouts; 31 minutes at `-j 6`. The most missed are in
  `nav.rs` (27), `operations.rs` (17), `reorder.rs` (15) and
  `query.rs` (15).
- The specification change: `split_active` puts the new pane on the
  left of the focused one instead of the right. It fails 29 tests in 5
  files (`src/tests.rs`, `mode.rs`, `snapshot.rs`, `persistence.rs`,
  `layout.rs`), most of which use a split to set up and then hold where
  the panes are; the crate's dependents' tests (`rdeps`, the daemon e2e
  binaries left out) all pass.

Two other changes tried for this fail no test at all, in the crate or
its dependents: showing the tab on the left when the shown tab closes
(instead of the one that takes its place), and opening a new tab right
after the shown one (instead of at the end). Every test closes or opens
with the last tab shown, where the old and the new rule agree.

### 4.2 The property-test comparison (2026-11-29)

`crates/horizon-board/tests/rank.rs` checks `rank_between`'s contract
(a valid rank strictly between the bounds, `None` exactly where there is
no room or a bound is rejected), written once, over the same shape of
generated bounds with each library, 10,000 cases each.

| | examples (`rank.rs`'s own tests) | proptest | ephyra |
|---|---|---|---|
| `rank.rs`'s 68 mutants missed | 13 (+1 timeout) | 12 (+1 timeout) | 12 (+1 timeout) |
| Run time | — | 0.05 s | 0.03 s; 1.5 s with coverage |
| An injected bug's counterexample | — | shrunk to `("a", "ay")` | not shrunk: `("qw", "qwo")` |

- The two libraries missed the same mutants.
- The property caught three the examples miss (`between_strs` always
  `None`, two in its midpoint arithmetic): the example of midpoints
  asserts only `if let Some(mid)`.
- The examples caught two the property misses: a rank `"a"` issued
  before `"b"`, and `after` always appending. Both pass the
  single-call contract; the example that inserts 1,000 times at either
  end catches them, because it holds two facts the contract does not
  say — repeated insertion never runs out of room, and ranks grow
  slowly.
- ephyra shrinks with the shrinker its generators carry; a generator
  written as a plain function has none, so its counterexample stays as
  found. proptest shrinks through its combinators.
- ephyra's coverage mode ran under nextest as under `cargo test`
  (`--features ephyra/coverage`, `RUSTFLAGS="-C instrument-coverage"`,
  its own target directory, `EPHYRA_COVERAGE_FILTER=horizon_board::rank`).
  It reached all 11 functions of `rank`; the lines never run were the
  guards its own input check makes unreachable and lines holding a `?`.
  The report is an HTML page, with the data as JSON in it; a passing
  run prints nothing.
- Failures are kept beside the test file
  (`tests/rank.proptest-regressions`) by proptest and in
  `crates/horizon-board/.ephyra/` by ephyra.

`rank` is small enough that random inputs reach all of it, and the
generator above was a plain function, so this run could show neither
ephyra's coverage-guided search nor its shrinking. §4.3 compares them
again where they can differ.

With ephyra chosen, the bounds became a `#[derive(ephyra::Arbitrary)]`
enum of ranks built from `ephyra::gens`; the same kind of injected bug
then shrinks to `Extended { lo: "a", more: "b" }`, the bounds
`("a", "ab")`.

### 4.3 The comparison on a parser (2026-11-29)

`crates/horizon-terminal-core/src/core/osc_notify/properties.rs` checks
`OscNotificationScanner` with two contracts, each written once:

- cutting a stream into chunks anywhere changes nothing it gives
  (bytes for the parser, notifications, OSC 7501 messages, what is left
  unread), over raw streams of up to 64 bytes: any byte, or bytes drawn
  from what the sequences are made of (`ESC ] 9 ; 7 4 5 0 1 BEL \ a`);
- a stream built from pieces whose effect is known (text, CSI, OSC 0,
  OSC 9 with BEL or ST, OSC 777 `notify`, ConEmu progress), cut
  anywhere, gives exactly the parser's pieces and the notifications.
  ephyra's pieces are `#[derive(Arbitrary)]`, so they carry a shrinker.

10,000 inputs each; lines of `osc_notify.rs` before its tests (153 that
count) reached, by cargo-llvm-cov; `osc_notify.rs`'s 98 mutants caught
with each test alone:

| Input | Library | Lines reached | Mutants caught |
|---|---|---|---|
| any byte | proptest | 49 | 6 |
| any byte | ephyra | 49 | 7 |
| any byte, `loops::fuzz` on coverage | ephyra | 49; 57 with 200,000 inputs | — |
| the sequences' bytes | proptest | 124 | 16 |
| the sequences' bytes | ephyra | 126 | 13 |
| pieces | proptest | 129 | 66 |
| pieces | ephyra | 129 | 68 |
| the 19 example tests | — | — | 78 |

- The libraries differ by a mutant or two either way; the input's shape
  and the contract decide what is reached and caught.
- Any byte never makes `ESC ] 9 ;`, so nothing past the classification
  runs. ephyra's coverage-guided fuzz loop reached the digits of `ESC ]`
  with 200,000 inputs but never a 9, 777 or 7501 followed by `;`; the
  report's samples were all of random origin, and whether mutated seeds
  were kept was not checked.
- The chunking contract compares the scanner with itself, so a change
  that behaves the same however the stream is cut passes it: it catches
  few mutants on any input.
- All 80 mutants any set caught, but 11, are caught by the pieces
  property; the examples alone catch those 11: the 64 KiB payload cap
  (no generated stream is that long), `unread` in the middle of a
  stream (the contract reads it only at the end), and OSC 7501 (no piece
  is one).

An injected bug (a chunk ending right after an ESC drops it), the pieces
property with each library:

- proptest failed after 50 passing cases and shrank the input to three
  pieces and one cut.
- ephyra failed after 15 and shrank it to two pieces and one cut (9 of
  47 shrink candidates accepted). With coverage on, its suspects ranked
  `scan_pass`, where the bug was, first (`HIGH`), as the span of the
  whole function (lines 218-282); the property's own code came second.
  It also warned that coverage stopped growing at input 17
  (`coverage_plateau`: "the generator may be too narrow").

`ephyra check` runs a generator marked `#[ephyra::generator(predicate)]`
over 10,000 inputs, checking that every value, shrink candidate and
mutant satisfies the predicate. With the pieces' generator changed to
allow an empty OSC 9 body (which gives no notification), it failed on
the second input with `Nine { body: "", st: true }`; the pieces property
over the same generator fails too, but as if the scanner were wrong.
Properties whose strategy never discards are listed and not checked.

What ephyra's coverage takes here: a separate target directory built
with `-C instrument-coverage`, the terminal engine included. kache's
sealed build-script outputs do not build into a fresh one (`kache: the
existing OUT_DIR for … links to a sealed build-script run`), so it was
built with `KACHE_DISABLED=1`. Uninstrumented, ephyra's tests run as
plain tests, like proptest's.

### 4.4 The model of `Workspace` (2026-11-29)

`crates/horizon-workspace/src/tests/workspace.qnt` models the workspace
as one tab group whose tabs each hold a row of panes, every pane showing
a terminal session: Quint has no recursive types, so the tree is cut to
the shape the `close_*`, `terminate_session_*` and `activate_*` tests
use. Its actions are `open_tab_with_new_session_activated`,
`split_session_with_new_session` (horizontal), `close_pane_or_tab`,
`close_pane`, `close_tab_in`, `activate_tab_in`, `activate_pane`,
`reveal_pane`, `terminate_session` and
`attach_existing_session_to_split_activated`; its state is the tabs
(panes and active pane), the shown tab, the focus, the sessions with
their display numbers, and which pane shows which session. Three
invariants hold over its runs: focus is the shown tab's active pane,
every pane is in exactly one tab, and every pane shows a session the
workspace has and no other pane shows.

`src/tests/model.rs` is the Driver: it numbers panes and sessions in
the order the workspace makes them, as the model does, and reads the
same state back from `Workspace`. 300 traces of 20 steps run in about
2 s under nextest.

The three specification changes of §4.1, each made in the code with
the model left as it is:

| Change | The model test (runs failed) | The crate's 203 example tests |
|---|---|---|
| a split puts the new pane on the left | 5 of 5 | 9 fail |
| the shown tab closing shows the one on its left | 10 of 10 | all pass |
| a new tab opens right after the shown one | 5 of 5 | all pass |

The second shows only where a shown tab in the middle of three or more
closes; with 100 traces it was caught in 9 runs of 10.

Mutants of `operations.rs`, `layout.rs` and `session.rs` (246; 23
unviable), each test set alone:

| | caught | missed |
|---|---|---|
| the crate's example tests | 191 | 32 |
| the model test | 91 | 132 |

- The model catches 2 the examples miss: `keeping_focus_unless`
  putting back the shown tab (`==` to `!=`), and `close_pane`'s guard
  (`||` to `&&`: a pane of a tab not shown, while one pane is on
  screen).
- Of the 102 only the examples catch, most are outside what the model
  has: views and plugins, split weights, session activity and titles,
  nested groups and their dissolving, vertical splits, the cursor, and
  the operations it does not call (`close_active_*`, `show_session`,
  `*_with_view`, `terminate_session_with_derived`, ...).
- Twelve are in what it calls. Two are return values the Driver does
  not compare (the sessions `close_tab_in` and `detach_pane` return);
  the rest need a shape the model does not make — more than one group,
  a vertical split, a pane the workspace does not have — or change
  nothing where there is one group (`detach_pane`'s `focused`,
  `without_pane` collapsing a one-child split that `flatten` collapses
  anyway).

Adopting the first change is one edit to the model (`insertAfter` to
insert before the target, in `splitBeside`), against the 9 example
tests that fail.

Owner decisions (2026-11-29):

- The model test runs in the gate on a random seed: each run tries
  other traces, and a failure is a real divergence between the model
  and the code.
- The model grows before example tests are replaced (§4 step 4): the
  return values, panes of views, vertical splits, and a second group
  beside the first. A tree of any depth cannot be a Quint type, so each
  is bounded.

### 4.5 The model grown (2026-11-30)

The model now has the workspace as a row of tab groups and panes under
no group (the root's horizontal split, or its one child), each group
with its own tabs and shown tab, each tab a tree of panes at most two
splits deep (a split along either axis whose children are a pane or a
split of panes along the other), each pane showing a terminal session or
a view of none. Beside the actions of §4.4 it calls
`open_tab_with_view_activated`, `new_tab_at_cursor_with_new_session`,
`split_session_with_new_session` and `split_session_with_view` along
either axis, and `split_cursor_with_new_session` and
`split_cursor_with_view` on a group's strip, left or right (the Driver
puts workspace mode's cursor on the strip and leaves the mode after).
The state read back adds the groups, the group that last had focus,
and what each operation returned. `workspace.qnt` is 752 lines and
`model.rs` 442; 300 traces of 20 steps run in about 3 s.

Two changes in code only a second group reaches, each with the model
left as it is: putting a group added on the left on the right instead
failed 5 runs of 5; leaving the last focused group as the last group,
not the first, when it dissolves failed 1 run of 5 (it shows only with
three groups or more, the dissolved one the last focused).

The mutants of §4.4 again, with the grown model:

| | caught | missed |
|---|---|---|
| the crate's example tests | 191 | 32 |
| the model test of §4.4 | 91 | 132 |
| the grown model test | 123 | 100 |

- The grown model catches all the first did, and 7 the examples miss:
  the 2 of §4.4, the session `split_cursor_with_new_session` returns,
  `close_tab_in` and `detach_pane` rebuilding a group without its `id`
  field, the last focused group moving when a group dissolves, and
  `detach_pane` deleting its arm for a group.
- Of the 75 only the examples catch, 73 are outside the model: split
  weights (22, in `set_split_weights` and `flatten`), sessions'
  activity, titles, parents and references (25), changing a pane's
  plugin (3), and operations the model does not call (23:
  `close_active_*`, `close_cursor_pane`, `close_visible_pane`,
  `*_tab_index`, `show_session`, `show_tab_of`,
  `split_active_tab_with_view`, `terminate_active_session`,
  `terminate_session_with_derived`).
- 2 are in what it calls: `without_pane` keeping a one-child split
  (deleting `match` arm `1`), which `flatten` collapses after it but
  for its weight, and `dissolve_lone_groups` moving a cursor on a
  dissolved group's strip to its pane, which the Driver never sees
  because it leaves workspace mode right after the split.

The model's runs are generated by the `quint` process when the test
starts. cargo-mutants sets each mutant's time limit from the unmutated
test's time; at `-j 6` the generation alone outran it (killed at 14 s),
and 42 mutants of an earlier run were counted as timeouts with the code
never run. A run that includes the model test passes a fixed
`--timeout` (120 s here).

### 4.6 Replacement and the measures again (2026-11-30)

A test of `src/tests.rs` or `src/tests/groups.rs` was a candidate when
it called only operations the model calls (or the test-only
`split_active` and `open_tab` over them, and `activate_tab_in` /
`activate_visible_pane` to set up), and every assertion was on what the
replay compares: the layout, the focus, the last focused group, the
sessions and their numbers, the session each pane shows, and what the
operation returned. A test that also asserts a title, a kind, a plugin,
a summary, a query of its own (`visible_index_of`,
`pane_location_for_session`, ...), the cursor or persistence was kept.

22 were candidates. cargo-mutants over the whole crate, every test
included, `--timeout 120`:

| | caught | missed | unviable |
|---|---|---|---|
| before the deletion (204 tests) | 606 | 119 | 89 |
| without the 22 | 605 | 120 | 89 |

The one new miss was `is_active_pane` returning `true`: one candidate,
`is_active_pane_reflects_the_tabs_own_active_pane_by_id`, held that
query's own answer, which the replay does not call. It was put back,
and catches it; the other 21 are deleted, and the missed set is the one
before. Before the model (§4.1) 125 were missed and 5 timed out.

The measures of §4 against §4.1:

- Tests: 183 (182 examples and the model test), against 203. The two
  test files are 361 lines shorter; the model is 752 lines of Quint
  and 445 of Driver.
- Missed mutants: 119, against 125.
- The change of §4.4's table (a split puts the new pane on the left),
  made in the code: the model fails 5 runs of 5, and 8 example tests
  fail, against 9. Adopting it is the one edit to the model, and the
  8: tests of view panes, plugins and persistence
  (`split_active_tab_with_view_*`, `a_plugin_view_carries_*`,
  `tab_panes_reports_*`, `splitting_a_target_session_with_a_view_*`,
  and four of `persistence::tests`) that split to set up and then hold
  the panes' order beside the fact they are about.
- The other two changes of §4.1 fail no example test, as before, and
  the model as in §4.4.

The 8 were then rewritten (owner decision 2026-11-30): a saved pane is
found by its id rather than its place in the layout, and the panes on
screen are compared before and after, or counted. The same change now
fails no example test, and the model as before; the mutants of the
functions they reach that the rewritten tests miss, the old ones missed
too.

A mutant is run once, on one random seed, so a fact the model reaches
only in a rare state (three groups, say) is caught in some runs and not
others; both measures above are of one run each.

### 4.7 The remaining tests reviewed (2026-11-30)

Each of the 182 remaining example tests was read for the fact it
checks. Most hold a fact of their own the model does not: moving and
swapping, navigation, resizing, arranging, the mode's cursor, the saved
state and its validation, sessions' activity, the commands' enablement.
The rest:

- held only what the model or another test holds;
- built a state validation refuses (an agent's plugin on a pane of no
  session) and asserted the title it gave;
- restated the code (the destructive flag computed with the product's
  own `matches!`; the command list's order, count and titles), or held
  less than their name (a strip's close never said which tab closed);
- named code that is gone in their comments, or had a name their body
  does not check.

What was done (owner decision 2026-11-30, in this order):

1. The replay checks, beside what the model compares, that every state
   it reaches is in its canonical form and reads back from its saved
   state as itself. It catches no mutant the examples miss; it holds
   both for states no example builds.
2. 18 tests were deleted and 4 changed: the command list is checked for
   what a key binding relies on (a kebab-case `name` of its own), the
   strip's close for the tab it closed, the snapshot for each pane's
   own title and the focused one's (`active_title`), and the two tests
   on a refused state use a view's plugin. The title format
   (`Terminal #n`) is asserted in one place, `session_summaries`'.

cargo-mutants over the crate: 117 missed before the deletions, and the
same set after (the first run after them missed `active_title` and the
snapshot's pane lookup, which deleted tests had held through titles;
the snapshot test now holds both). Tests: 165 (164 examples and the
model test).

3. The product code nothing outside the tests called was deleted with
   its tests (owner decision 2026-11-30): `close_cursor_pane`,
   `close_active_pane` and `close_visible_pane`,
   `terminate_active_session`, `tab_summaries`,
   `lineage::order_as_lineage_tree` and `enclosing_repo_root`,
   `commands::filter_command_entries`, `split_render_plan`, and
   `abbreviate_directory`'s repository branch, which its one caller never
   took. Two facts their tests held move to the paths the shell takes:
   that `x` closes the cursor's pane when it is not the focused one, to
   `close_cursor_pane_or_tab`, and that "the active session" is the
   cursor's, to `cursor_session_id`. `visible_pane_id` and
   `active_visible_index` became test-only.

cargo-mutants over the crate after it: 117 missed, the set before but
for the 5 of the deleted code. The first run missed `group_tab_summaries`
and `tab_title`, which the deleted `tab_summaries` test had held; a test
of a group's strip summaries now holds them. Tests: 147 (146 examples
and the model test).

### 4.8 Properties for the invariants (2026-12-01)

Four facts that were written as one example each are properties now
(ephyra, §2.2), over inputs built by the crate's own operations, so a
generated tree or workspace is one the workspace makes:

- `nav.rs`: the panes' rectangles tile the viewport in the tree's
  order; a move goes nowhere exactly from a pane at that edge, and
  otherwise to a pane touching that side and overlapping across. Trees
  are made by `split_beside` and `flatten`, with weights 1 to 9.
- `resize.rs`: a step moves share between the part and its neighbor
  alone, never leaving either under its least, the step asked where it
  fits.
- `reorder.rs`: two views swapped trade places (their paths down the
  tree), the panes, the focus and the canonical form are kept, a tab
  one of two panes left has the other active, and views that are one,
  one inside the other, or not in the tree are not swapped. Workspaces
  are made by splitting, opening tabs, splitting beside a strip, a new
  tab at a pane, and focusing. A group with what is in another group
  is left to the examples: that rule (the outer group is swapped)
  would be restated in the property.

7 examples were deleted and one shortened. cargo-mutants over the
crate: 104 missed against 117 before, none new; of the 13, 9 are the
properties' (`collect_rects` and `overlap_span`, `swap_nodes` and
`representative`, `give`) and 4 the strip summaries' test of §4.7.
Tests: 144 (143 and the model test).

The first measure of it was wrong. The move property failed on a pane
0.001 wide, whose overlap across it held to the property's tolerance
(1e-3) rather than to the code's (1e-4). ephyra keeps a failing input
in the crate's `.ephyra/` and replays it first, and cargo-mutants runs
every mutant in the same copy of the tree: once kept, the input failed
every later mutant's run, which counted as caught (87 missed, a third
of them in code no property reaches). A property is run many times
(seeds vary) before a mutants run, and a fall in misses where no test
changed is read as this.

## 6. Second crate: `horizon-session-model` (2026-12-01)

`AgentModel::apply` folds what one attachment receives (ACP session
updates, permission requests and their answers, the session's end) into
the frame the pane draws. It is a function from a stream of events to a
state rather than a set of operations on one, and its central fact --
an item an id names is one item, where it first came, whose text a
chunk extends, a snapshot replaces, `null` empties and an absent field
leaves -- holds alike for messages, thoughts, tool calls' output,
compactions and permissions, which a Quint model could write only
through text abstracted to tokens. It was written as properties
(owner decision 2026-12-01), in `src/agent_model/properties.rs`, over
`agent_model` alone; `agent_view`, which turns the frame into what the
pane shows, kept its tests.

Each fact is written once, in `Expected::step`, a reference of the
contract: the items (keyed items in first-seen order with what their
updates left in them; notices, errors and turns' ends as lines where
they came, a notice's description after its title, an error stop's
message before its end, the same end said again ending nothing), the
settled revision (moving when an item of an ended turn is updated, or
the fold starts over), and the phase and the stop result (kept until
the session runs again). Three properties compare the fold with it
after every step of generated streams of up to 24 steps over three ids
of each kind, 5,000 each.

cargo-mutants over the crate (374 mutants, 43 unviable):

| | caught | missed |
|---|---|---|
| before (51 tests) | 240 | 91 |
| the properties alone, `fold.rs` (123) | 57 | 56 |
| after: 3 properties, 5 examples deleted (48 tests) | 247 | 84 |

- None is missed that was caught before. The 7 the properties add: a
  repeated end (4, in `apply_state`), the settled revision's boundary,
  a user's chunk, and a thought's snapshot.
- What the properties alone miss in `fold.rs` is outside them: a tool
  call's name, title, status, kind and content; the config options;
  the subagents; a permission's reason; the turn's clock (an elapsed
  time is not compared). Two are equivalent mutants (`end + 1` to
  `end * 1` in `touched`, whose `TurnEnded` is never updated; the
  `StopReason::Error` arm, whose fallback gives the same).
- The deleted examples held only what the properties hold: chunks and
  snapshots per id, a snapshot replayed, thoughts by id, the settled
  revision, and notices, compactions and a failed turn as lines. The
  properties ran 30 times (seeds vary) before the mutants run, as §4.8
  learned to.

The remaining 46 tests of the crate were then read as §4.7 read
`horizon-workspace`'s. Most hold a fact of their own: the views of tool
calls and receipts, the adapter's turns and notices, the config
options, subagents, the session title, `status()` and the approvals.
The rest, and what was done:

- held what the properties or another test hold: the tool call's
  upsert by occurrence (kept for what is its own: the title from the
  name, running while in progress), a re-sent permission request, an
  idle without a reason, and the commands' count in a receipt (one
  test deleted);
- held less than their name: a burst's range (its other items had no
  tool calls; a command after the text now stands outside it), a
  thought streaming after text (never reached; added), the ended
  turns "worded once" (the kept units are now checked to be the same
  ones), the notices "after the turn" (renamed), and the summary
  wording of a test whose own facts are the failed flag, the calls'
  statuses and bodies (the wording, a fixture's, dropped);
- tested a helper on its own: `first_user_message_text`, whose
  unclamped text nothing reads, folded into `derive_title_from_items`
  with its two tests deleted; the test of a transcript with no user
  message now gives it an assistant's;
- named code that is gone in comments, here and in `horizon-agent`.

A literal table of turn ends to turn states was kept: it is the
decision that a halted turn reads as failed, not a copy of the match.
cargo-mutants over the crate: 83 missed of 371, none new. Tests: 45 and
one ignored timing.

Two facts written as examples were then made properties over the same
streams (owner decision 2026-12-01; the generator now gives tool calls
a status too):

- `status()` is the phase, a running one with a tool call in progress
  read as running a tool, and, when idle, how the last turn ended or,
  with none since it last ran, whether a message has come. The example
  of it was deleted, and the status asserts of three others.
- Adapting with the turns kept from before (`SettledUnits`) gives what
  adapting afresh gives, after every step. Its first run failed, on
  three steps: a tool call, a turn ended, then a permission request for
  that call. An ended turn's wording depended on more than its items:
  its calls show the approvals pending on them, which a request or an
  answer elsewhere in the frame changes without the settled revision
  moving, so a kept turn kept a stale approval (a `task` child's
  approval, answerable across its parent's turns, is the case it would
  meet). The adapter now keeps, with each ended turn, the approvals it
  was worded with, and words it again when they differ (owner decision
  2026-12-01: the adapter, not the fold's revision, as it is the
  adapter's dependency). The failing input is in `.ephyra/regressions/`.

cargo-mutants over the crate: 81 missed of 375, none new. Tests: 46 and
one ignored timing.

The facts left for later, which nothing checked (2026-12-02), are now
checked. The fold's reference also has a tool call's kind (a kind this
client has no drawing of, `switch_mode`, drawn as other), its locations
and its content (text, nothing of a block that is not text, a change's
files where it leaves them and whether each was added, and its patch),
each left, emptied or replaced as an item's text is; and a permission
request's reason (its title, with its description when that is not
empty) and, when another session asked, that session as the task's.
The generated steps carry them, and breaking any one of the mappings in
the fold fails the property. A session that failed says why its last
turn did (`words()`, read by the session list): an example beside the
other statuses', as a property's reference would copy the branch. No
example held these facts, so none was deleted. cargo-mutants over the
crate: 81 missed of 375 before, 60 after, none new.

## 7. Third crate: `horizon-agent-host`'s mapping (2026-12-02)

(The crate, with what follows, was replaced by the runtime on oi-kit in
131ed36d, the same day; the record is kept for what it learned.)

`Mapper::map` turns a session's events into what one attachment sends:
ACP session updates, permission requests and their withdrawal. Its
updates are what `horizon-session-model`'s fold (§6) reads, and its
central rule -- the ids messages, chunks and thoughts are given -- has
its meaning only there: a commit that missed its stream's id would be a
second message on the pane. It was written as properties (owner
decision 2026-12-02), in `src/hub/mapping/properties.rs`, over generated
streams of events (messages from each role, chunks, reasoning, tool
calls and their ends, approvals and answers, turn ends, states, errors,
provider requests, compactions, titles):

- **End to end**: the mapper's updates are folded by the client's fold
  (a dev-dependency on `horizon-session-model`), and the frame is
  compared after every event with `Shown`, which says once what each
  event shows: each message once with its committed (or, uncommitted,
  streamed) text, every thought, each tool call's last status, an error
  shown now or held for how the turn ends, a turn's end shown when the
  session next goes idle, compactions, the title, the phase.
- **On the mapper's output**, what the frame does not show: approvals
  asked as they come or, after a replay, once and only while pending,
  and withdrawn once; a replay gives what was given live but the
  notices, and the same events give the same updates.

cargo-mutants over `hub/mapping.rs` and `hub/tool_call.rs` (113
mutants, 27 unviable), the hub's tests only:

| | caught | missed |
|---|---|---|
| before (`hub::`'s examples) | 55 | 31 |
| with the properties | 60 | 26 |
| examples the properties hold deleted or trimmed | 60 | 26 |
| the remaining tests reviewed | 60 | 26 |

- None is missed that was caught. Of the 5 the properties add, two are
  an auto-continue's id (it would have landed on the open stream's
  message), one the compaction's counter, one an idle clearing the
  stop reason.
- 9 examples were deleted (the same sequence, a turn end's idle, a
  replay's approvals, four on stream and commit ids, errors, a title)
  and three trimmed. Deleting them first missed the error code a failed
  turn's stop reason carries (-32603), which the fold does not read: a
  test of that part was put back.
- What the properties miss is outside them: the tool calls' kind,
  title, locations and content (`tool_call.rs`, kept as examples), the
  config options, `fork_point` and `parse_session_id` (whose callers'
  tests outside `hub::` were not run here), and an approval's title.
- The remaining tests of `hub/mapping/tests.rs` and `hub/tool_call.rs`
  were then read as §6's were. The replay property did not check what
  its name says: it dropped the notices from both sides, so a replay
  showing them would have passed; it now drops them from the live side
  only, and the streams have rate limits. The end-to-end property now
  compares a tool call's output too. Two examples were deleted (the
  message ids' spelling, which nothing reads; a user message without the
  `_meta` removed before), the cursor tests read the message a cursor
  stands before rather than the ids' spelling, the model option's test
  no longer computes its expectation with `model_option`, and the tool
  call's test no longer passes its own output through. Deleting the id
  test first missed the counter's step at a tool call, which parts the
  thoughts around it; a test of that was added. `SessionFacts`'
  `parent_session_id`, read by nothing, was removed, and comments naming
  `_horizon/*` notifications and `SessionInfoMeta` mended.
- The other tests of the crate need the source in a git repository,
  which cargo-mutants' copy is not; the run was filtered to `hub::`.
  Its copies are made in `TMPDIR`, which here is a tmpfs: copies of
  stopped runs stayed there and, with six builds of this crate at
  once, the machine ran short of memory. Runs now set `TMPDIR` under
  `target/` and use `-j 3`.

## 8. Fourth crate: `horizon-board`'s model (2026-12-02)

`fold` is a few lines (a task stored or imported replaces the one of its
id; a message is added to its task) and the substance of `model.rs` is
`tree_order`, the board's tasks as a tree, and `read_position_advances`;
all are pure, so all were written as properties (§2.2; owner decision
2026-12-02), in `src/model/properties.rs`, over generated boards:

- the tree lists every task once, each task below the top under its
  parent, a task whose parent is not on the board at the top, and the
  children of one parent, and the top before any loop, in rank order,
  ties as given; the top level alone is the tasks with no parent, in
  rank order;
- a task is as it was last stored, with the messages added since;
- a read advances only past what was read, an unknown position being
  unread and an unknown message never advancing.

Two examples were deleted (the top level leaving out filtered children,
a parent's order then its children's); the one on loops keeps the loops'
own rule, and the one on a deep chain the absence of recursion.
cargo-mutants over `model.rs` (24 mutants, 2 unviable): 6 missed before,
all in `read_position_advances`, which only `horizon-logd`'s tests
reached; none after.

## 9. Fifth crate: `horizon-terminal-core`'s stream (2026-12-02)

`Stream` is what a view is sent of a terminal: its state when it asks,
then what the PTY writes, until the view is too far behind; then, once
it has caught up, the screen's part of the state at once and the whole
of it after the output has been calm. It read the time itself; it is
now given the loop's at each step (`said`, `wrote`, `pay` take `now`),
the loop passing `Instant::now()` (owner decision 2026-12-02: an
argument, not a clock threaded through the loop). Its facts are about
a terminal's contents, which a Quint model cannot hold, so they were
written as properties, in `src/session_loop/properties.rs`, over
generated sessions (a view asking, taking in all or half of what it was
sent, stopping; the terminal writing lines or a flood past the bound;
time passing, the loop's timer paying when due; holds let go; resizes):

- a view that takes in what it is sent has, once all is taken in and
  the output has calmed, the terminal's own screen and size, and never
  stays owed the whole state after the screen's part;
- a view is sent nothing before it asks or after it stops, the state
  first when it asks, and never more output ahead than the bound and
  one write;
- the whole state the timer sends comes to a view that has taken in all
  it was sent, at least `CALM` after the terminal last wrote.

The example that checked the catching up through the real loop, waiting
300 ms of real time, was deleted. Deleting it first missed three things
it had held by the way: the drain's bound on chunks taken in at once
(now a test of its own), a bell sent where none rang (the clipboard
test now refuses one), and the catching up itself, which the generated
floods had been too small to reach (a flood is now past the bound).

The loop's other tests were then read as §6's were. A failsafe test
asserted the bell before the title, which is the order the code sends
them in, not the order the bytes had them: it now checks that each came.
Three tests asserted how the scanner or the engine reads what the loop
forwards; they now check that it is forwarded, and the engine's rule
that a program's own background wins over a pushed scheme moved to the
core's tests. A test of a client's bytes keeping their order checked a
channel's FIFO and was deleted; the hand-over test cuts inside a
character too, as its comment says; stale comments were mended, and the
one trace event nothing observed went with the `tracing` dependency.

The query-before-keystroke test did not reach the drain it guarded
(checked afterwards, 2026-12-02). The loop drains the PTY's output at
the top of each turn and again in its input arm, before a client's bytes
are written; the arm's is the one the ordering rests on, the top's being
about output before the other arms. The test queued the query and the
keys before the loop's thread started, so the top's drain always read
the query first: with either drain removed it passed 40 times of 40,
with both it failed 40 of 40. The arm's work is now a function of its
own (`forward_input`: drain, then write), tested directly with a query
queued and no thread (owner decision 2026-12-02); with its drain removed
the test fails. The threaded test caught nothing the new one does not,
and was deleted. cargo-mutants over the file: 13 missed of 64, none new,
`forward_input`'s three caught.

That test was itself one case, a query and a key; the fact is about any
order of the PTY's output and the keys, so it was then written as a
property in `src/session_loop/properties.rs` (owner decision
2026-12-04): over generated output (text, the background color or the
terminal's status asked, a question cut across two reads) and keys, a
key is written once the questions in what the PTY said before it are
answered, in order, up to `PTY_DRAIN_BUDGET` chunks, the rest left for
the loop. It fails with the drain left out and with the budget one
less or one more; the example was deleted. cargo-mutants over the file:
13 missed of 64, as before, none new.

cargo-mutants over `session_loop.rs` (61 mutants, 3 unviable): 21 missed
before, 13 after, none new.

## 10. The terminal's glyphs (2026-12-02)

`horizon-shell-runtime`'s `terminal_glyphs.rs` (named in §2.2) draws the
box-drawing, block, sextant and Braille characters as shapes. Its facts
were written as properties and exhaustive checks, in
`src/terminal_glyphs/properties.rs`, over every drawn character and
generated cells (anywhere, at fractional places, sized for their font as
a terminal's cells are):

- a character is drawn as geometry exactly where `is_geometric` says;
- a fill is whole pixels inside its cell;
- two line characters side by side or stacked, facing arms of one style,
  both reach the edge where a plain line of that style does, and plain
  lines meet there, in as many strokes as the style has;
- the 60 sextants are every pattern of six sixths but none, all, the left
  and the right half, once, in order (the numbering's two gaps had no
  test);
- a rounded corner leaves its cell where a light line across that edge
  does, as wide;
- a line is as thick as its stroke wherever its cell is placed (added
  2026-12-03, below).

The rounded corner's property failed at once: at a fractional place a rounded corner stood a
pixel off the line beside it (`╭─` stepped), as its centre was laid on
the cell rounded first while a line's edges are rounded each on the
cell as given, and the shell's cells are at fractional places (an inset
and a column times a fractional width). A rounded corner now runs where
the light lines across its cell are drawn, and as wide (owner decision
2026-12-02). The shell always passes a scale of one, its lengths being
device pixels already, so the scale argument and the device-pixel
snapping only it used were removed with their tests (owner decision
2026-12-02).

The 25 examples were then read as §6's were: three deleted (the lines
reaching the cells' edges, which the meeting property holds with its
strokes counted; blank Braille, a subset of another; a cell's bounds
rounded, which restated the rounding), two renamed after what they
check, rect counts dropped where they are the representation, Braille's
dot one placed against the others rather than at the code's constants,
the crossed diagonals' second stroke compared with `╲`'s, and comments
left from GPUI mended.

cargo-mutants over the file, the glyph tests only (the crate's other
tests make Unix sockets whose paths outgrow the limit under the copy's
directory): 193 missed of 646 before, 29 after, none new.

On 2026-12-03 the rounded corner's property found, after 4576 passing
inputs, a cell where `╭` drew nothing (font size 11, the cell 5.5 px
wide at x = 0.25). A light line's edges were laid at fractions of the
cell, back on the cell as given, and rounded each: the vertical line's
came to 2.5 and 3.4999998, both rounded to 3, so `│` was not drawn, and
the corner, which runs where the lines are, gave up. A line was a pixel
thinner wherever both its edges came to a half (24 of 840,000 such
cells; a heavy line too). A line's geometry is now of its cell laid on
whole pixels, its offset in it the centre's rounded down, as Ghostty's
integer division is; so its thickness is its stroke's wherever the cell
is. The input is kept in both properties' regressions, and the
examples that pinned the half-pixel offsets of a 10 by 20 cell were set
to the whole-pixel ones.

## 11. A pane's focus lost when the panes are arranged again (2026-12-02)

What §2.3 left open was the shell's. When the tree's shape changes, the
arrangement (`src/workspace/arrangement.rs`) takes every pane on the page
out of the document and puts it back in the boxes built again, and
blitz-dom takes the focus away from a node taken out of the document and
does not give it back. The keys were given back only where a command
asked for them (`focus_active` after it), so a pane opened beside another
without taking the focus -- `horizon new terminal --split <session>`
from the command line -- left the keys nowhere: typed characters, and
the chord into workspace mode, reached no pane until one was clicked.
The workspace's tests ran the effects only where they waited on a read,
and so checked the page as it was before the boxes were built again;
run at each step, as the shell runs them at each frame, `x` reached no
pane.

`horizon-ui`'s `El::keep_focus` has the focus inside an element on the
same node again once the document is next laid out, unless a focus is
asked for by then, and the arrangement keeps each pane's focus before it
takes the pane out (owner decision 2026-12-02: mended where the panes are
taken out, for every change of shape, rather than by asking for the
active pane's focus after each one). The lent cursor's own giving of the
keys back after showing a tab (`lent_cursor.rs`) is the same case and
was removed with it. Checked by `tests/workspace.rs`'s control-plane test
(the keys stay with the first terminal after a pane is opened beside it)
and by `crates/horizon-ui/tests/moved_focus.rs`. The workspace's and the
terminal's tests now settle as every view's do, and `Driven::settle`, a
hook for those two, is gone.

## 12. The shell's own tests: `tests/workspace.rs` (2026-12-02)

The root package's tests stay scenarios (§2.3), so nothing replaces
them; they were read as §6 read a crate's, beginning with the
workspace's, where §11's fault had hidden.

- What was copied is written once. The page painted into pixels had
  been written out 21 times across six files (nine here), with the PPM
  for a person four times; it is now `horizon_ui::testing::paint` (§2.3)
  everywhere. Here, too: the display's scale set (five times), the
  colors across a box's sides and their runs (three), and a settle of
  the page's own in seven tests,
  some running its effects two or three times over, now one `settle`.
  A typed line is `type_text`, a node's text `text_of`.
- The shell is driven by its input (owner decision 2026-12-02): a pane
  is made active by a press on it, not by the model's `activate_pane`
  (five places); a pane is closed by `x` on it once a press has made it
  active, not with the model's cursor set; and the terminal on the
  left of the tab group is made by the palette's Split Left from the
  strip, not by the model's split.
- What two tests held: `split_left_from_a_strip...` was, once the
  helper above drove the palette, that helper and the second half of
  `a_pane_beside_the_tab_group...`; it was deleted, its one fact of its
  own (Tab in the mode goes round the group's tabs only) moved there.
- What a name said and the test did not: the tag "with its name" now
  checks the name is the pane's label; two comments saying the same of
  a card were made one.

cargo-mutants over `src/workspace/` with this file's tests alone: 251
caught of 715 before (321 missed, 143 unviable), and every one of the
251 caught after. The root package builds the shell again for each
mutant, 90 to 190 s, so the run took ten hours with three at once; the
run after measured only the 251, one at a time, after one with three at
once had been under way when the machine stopped answering (2026-12-03;
the cause was not found). Such a run is costed before it starts.

## 13. The terminal view's tests: `tests/terminal.rs` (2026-12-04)

Read as §12 read the workspace's. No test held what another did, and
none was deleted or had an assertion loosened, so there was nothing for
cargo-mutants to check (§3 checks what a deleted test detected). What
was copied is written once:

- the waits: the file's own `wait` (ten seconds, the page laid out
  alone) and ten loops of its own are `until` (§2.3), the page settled
  as every view's tests settle it; the flood's two waits keep their own,
  as one leaves the page untouched on purpose while the flood is read
  and both wait a minute and say how much was sent;
- a drag along a row (four times), the selection's ends, what a copy
  takes (twice), the display's scale (three times), the wheel's event
  (twice) are each a helper; a cell's place is read from the view's
  box, which a test of a narrower view had written out again with its
  width;
- a painted picture is read through `Picture` rather than with the
  width written into the indexing, and written for a person, with
  `HORIZON_TEST_DUMP`, by one helper as a PPM (it was raw RGBA in two
  places and RGB in a third).

## 14. The extensions' host: `tests/extension.rs` and `tests/preview.rs` (2026-12-04)

Read as §13 read the terminal's. What was copied is written once: the
shell opened (five times in `extension.rs`, once in `preview.rs`), a
pane of the Markdown view made on a file (three), a pane of one of the
fixture's views asked for (ten), what a pane keeps (four), whether the
view chooser lists a title (two), a session an extension hosts kept by
the workspace (three), its summary (two), a component's path where
cargo builds it (five), a directory of the test's own (seven), and the
page settled after what was done (eighteen in `extension.rs`, six in
`preview.rs`). Two keys made as events by hand are pressed as every
other is; the module's doc, which named two components and an old build
command, says what the file holds and that `scripts/extensions.sh
build` and `scripts/agent.sh build` come first. A test that ended by
settling the page and asserting nothing now asserts what it says it
goes on saying.

One fact was held twice, the Markdown view's `back` carried out by
name; split (§15), it is one test.

## 15. Long scenarios split (2026-12-04)

Of the root package's 191 tests, 25 ran past 60 lines. Split as §2.3
says:

- `extension.rs`: `an_extension_is_shown_in_a_pane...` (147 lines, 28
  checks) and `the_shell_s_own_markdown_view_is_the_extension` (73, 24)
  are thirteen tests over two pages (`pages`) and a pane on the first
  (`on_the_index`). The two had held a link followed, `back` by name and
  a missing file refused each; those are one test each now. Of what §14
  had taken for a second fact held twice, a file read again, the three
  places are three facts: a file overwritten, one gone and written
  again, and the page still once it is read.
- `workspace.rs`: the control plane's scenario (119 lines, 17 checks)
  is five tests over one `Control`, which asks from another thread as
  the socket's listener does; a session ended is refused when ended
  again in the test that ends it. The tag's drag (65, 16) is three, and
  what a program says of its state (64, 15) five over one `Reporting`;
  of those, the mark of news looked at keeps the steps that make the
  news, as the fact is that order.
- `extension.rs`, again: an extension used from a file (93 lines, 16
  checks) is five tests over `with_a_markdown_of_another_build`, and a
  view over the workspace (73, 15) four over
  `with_a_view_over_the_workspace`.

Measured on a machine at rest (2026-12-04, 24 cores, three to five
runs each, one test at a time): a test with a wasm guest in it is no
slower alone than one without (0.17 to 0.32 s against a terminal
test's 0.17 to 0.22 s; the shell's eight extensions read take 0.1 to
0.2 s more than one), and one with an agent session takes 0.34 to
0.41 s whether the agent is the real one or the scripted one. A guest
takes the process from 6 threads to 34, however many components. The
whole run, 1,225 tests, took 23.6 to 24.2 s with four such tests at once
(the `wasm-guests` group, `.config/nextest.toml`), 17 s of which the
group's 120 took; with 8, 12 or 24 at once the group alone was faster
(8 to 19 s) and the whole run slower and uneven (24 to 41 s). Four stays,
and each test with a guest adds about 17 s / 120, 0.14 s, to a run. So
those tests are split too (owner decision 2026-12-04, in place of not
splitting them, which rested on an older 1 s a test). Of what could make
a guest lighter to start, only reading the extensions a test uses, and
not the shell's eight, showed a gain to try; the scripted agent in place
of the real one showed none.

Tried in `extension.rs` (2026-12-04): its tests read only the extensions
each uses (`open` the Markdown view alone, `open_with` what its
`Opening` names), the shell's eight left to the tests about them. The
machine was not at rest then (other builds ran, a load average of 12
to 50), so the time was uneven: the file's 38 tests took 8.8 to 12.7 s
before and 4.5 to 10.0 s after, four runs each, alternated. The CPU
time they used, which the load sways less, was 52 to 70 s before and
20 to 45 s after, three runs each, alternated. The other files with a
guest in them are to read only what they use too, as they are split.

Then split as the rest were, and reading only what they use:

- `extension.rs`: the agent session (79 lines, 11 checks) is five tests
  over `an_agent_session`, the theme settings (66, 14) five over
  `theme_settings`, an extension's several views (66, 15) five over
  `the_rows_view`.
- `preview.rs`: the control plane's preview (69, 11) is four over
  `InTheShell`.
- `sessions.rs` reads the list's extension, with the bar where a test
  reads the bar: the session manager (109, 30) is nine tests over
  `managing`, the listing (95, 22) eight over `listing`, the two
  cursors' (63, 11 and 87, 10) two and three, the pointer's (64, 19)
  five, the list left of the group (67, 10) two. A search that found
  one row once another was ended finds a row only one session has, as
  nothing is ended first now.
- `agent_view.rs` reads the agent's extension and the bar: the slash
  commands (83, 23) are six over `slash`, and a session after the agent
  extension is read again (81, 8) one for each way it is read again,
  over `ReadAgain`.
- `wiki.rs` reads the wiki and the agent's extension, which provides it
  the sessions: the comment and its thread (65, 18) are six.

What stays past 60 lines holds one fact over many steps: a page with
nothing to draw (two), a flood, a scale's pixels, and the chosen
session's tab shown in another group.

The last three files with a guest in them, `board.rs`, `status_bar.rs`
and `image.rs`, read only the one extension each uses and open the
shell with `support::open_shell`; none had a test past 60 lines. Each
file with a guest in it now reads only what it uses but `extension.rs`'
tests of the shell's own eight.

Then the tests of 60 lines or fewer that held more than one fact
(2026-12-05): of the 39 with two or more paragraphs, those whose
paragraphs are facts of their own were split, the steps before a fact
that needs them shared as a function; those whose paragraphs are one
fact's order stayed whole (a job that holds its extension until it is
done, a tab with a thread left and come back to, a package read again
and then built again, a view taken into a tab shown on the way, and the
terminal daemon's two). A split made a step a later paragraph had
relied on visible three times, each now in the test that needs it: a
session a provider hosts is ended once the provider has taken it in,
and a search, a drag and a click find their row without a step before
them. A paragraph that held what another test holds went with the
split: a drag inside the terminal's view, which
`a_drag_selects_cells_and_copying_takes_them` holds.

## 5. Open

cargo-mutants is run by hand, not in the gate (owner decision
2026-11-30).

