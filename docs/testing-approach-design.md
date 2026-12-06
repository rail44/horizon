# Testing Approach Design

Scope: how Horizon's tests are written so that the suite stays readable
and a change of the specification is a change in few places. It covers
what kind of test each shape of code gets, how existing tests are
replaced by those. The tools'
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
   written as properties instead.
3. `crates/horizon-board`: `model.rs`'s `fold` -- with `tree_order`,
   written as properties instead.
4. `crates/horizon-terminal-core`: `session_loop.rs`'s `Stream` -- its
   time passed in, written as properties instead.

### 2.2 Pure functions with an invariant: property tests

A function whose specification is an invariant over its inputs
(`horizon-board`'s `rank::between`, `horizon-terminal-core`'s
`OscNotificationScanner`, whose output must not depend on how its input
is chunked, the glyph geometry of `horizon-shell-runtime`'s
`terminal_glyphs.rs`) is tested by the invariant over generated inputs,
not by a list of examples.

The library is ephyra, from comparisons made on 2026-11-29. proptest caught as many mutants on the same targets;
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
(kache's sealed build-script outputs do not build into a fresh
instrumented one). ephyra is 0.0.1 and its API is not frozen: its version
is kept as it is, and the properties are mended when it is raised.

A failing input is kept in the crate's `.ephyra/regressions/` and
replayed first on every later run. That directory is committed, as
ephyra's own documentation says to (`src/regressions.rs`: "Commit the
directory to keep that guarantee for the whole team"). An entry whose generator has changed is skipped with a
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
  mouse it already held (rather than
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
  takes the renderer.

A test holds one fact, with the steps that fact needs and no others: a long scenario is split into a test for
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
effects only where they waited on a read, had kept from showing;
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

## 5. Open

cargo-mutants is run by hand, not in the gate.

