# Code database views

The current tree of a repository as SQL views (`docs/code-database-design.md`): its units
come from the SCIP index of each of its Cargo workspaces and Go modules, its quality axes are views and
one query per axis over them, and what depends on the project's own judgment comes from
its settings file. The facts are read by table functions: `git_tracked_files` (the file
set, this workspace's `git_history` extension, `../README.md`),
`read_scip`/`read_scip_symbols`/`read_scip_relationships`/`read_scip_metadata` (this
workspace's `scip_index`, over rust-analyzer's and scip-go's indexes), `read_text` (the source text), `read_json` (jscpd's
reports) and `read_ast` (the community extension sitting_duck: each source file's
tree-sitter syntax tree); everything else is a view. Nothing is stored except by
`refresh.sql`, a cache of the derived layers keyed by the state of their inputs and of
the syntax trees keyed by file content.

History is not here (owner decision of 2026-10-29: history is added back only when a
concrete question needs it as an expression in a query). The rebuild around SCIP, the
measurements behind it and what was removed are in
`docs/research/code-db-scip-rebuild-2026-10-29.md`; the agreement of SCIP's definitions
with the earlier tree-sitter units that it starts from is in
`docs/research/code-db-tree-sitter-roles-2026-10-29.md`, the axes in
`docs/research/code-quality-axes-2026-10-29.md`.

## Running

`code-db` is the way to use this layer from the shell. It is a Rust command in
`../code-db/`, built by `duckdb-ext/build.sh` into `duckdb-ext/code-db/target/release/code-db`
(written `code-db` below) and linked against the machine's libduckdb 2.0.1 as Horizon's
daemon is (`../README.md`). It reads the SQL files and the extensions of the Horizon
checkout it was built in, and works on any repository `REPO`:

```sh
code-db index REPO                       # inputs: one SCIP index per workspace, jscpd reports
code-db query REPO size LIMIT=20         # queries/size.sql, as a table
code-db query REPO coupling min_packages=4 FORMAT=box
code-db sql REPO my-question.sql         # any SQL file, after the same loading
code-db shell REPO                       # an interactive duckdb2 session
code-db limits REPO [--json]             # the limits the loading would set
```

- **`index REPO`** reads `00_load.sql` and `views/files.sql` to list the source files
  (`files`: the settings' `scope.exclude` applied) and the tracked `Cargo.toml` and
  `go.mod` and `go.work` files. It runs `jscpd.sh` over exactly those source files into
  `REPO/target/code-db/jscpd/{exact,normalized}`, then `rust-analyzer scip` once per Cargo
  workspace: every directory whose tracked `Cargo.toml` declares `[workspace]` (or a
  `[workspace.…]` table) and holds a source file, the repository root included. A
  workspace nested in another is indexed on its own (here `agent/`, `duckdb-ext/`,
  `duckdb-ext/code-db/`, `duckdb-ext/host-check/` and `plugins/web/engine/` beside the
  root).
  Then `scip-go index` (`SCIP_GO`, default `scip-go` on `PATH`) over the Go modules:
  every directory with a tracked `go.mod` that holds a `.go` source file; a module nested
  in another is its own module (Go's `./...` leaves it out of the outer one). The modules
  a tracked `go.work` uses are indexed together, in one run from the `go.work`'s
  directory (`GOWORK` set to it, a `./<module>/...` pattern per module; the deepest
  `go.work` when several use one): indexed one by one, scip-go names another workspace
  module's symbols with the version `.` instead of that module's own, so no reference
  between them would resolve. Every other module is indexed on its own with `GOWORK=off`,
  so a `go.work` that is not tracked is not read. scip-go loads the packages with the
  `go` command, which may download the modules' dependencies. Each tool is needed only when there is
  something for it to index. The indexes go to `REPO/target/code-db/scip/`, `root.scip`
  for the root workspace and `ws-<path with / as +>.scip` for the others
  (`ws-duckdb-ext+code-db.scip`), `go.scip` for a Go module at the root and
  `go-<path with / as +>.scip` for the others, `gowork.scip` for a `go.work` at the root
  and `gowork-<path with / as +>.scip` for the others; the index of a workspace or module that
  is gone is removed. Each tool's output is in
  `REPO/target/code-db/logs/`, and the time of each step is printed. Run it again after
  edits: nothing checks the indexes against the tree. On this repository the root takes
  about 3 minutes cold (`rust-analyzer` builds the build scripts and proc macros into
  that workspace's `target/debug`), the four others 7–64 s (the record above has the
  numbers).
- **`query`, `sql`, `shell`** read `REPO/.code-db.toml` when it exists (Settings file),
  derive the limits (Limits) and print them to stderr, set `repo`, the limits, the
  settings' values and the command line's variables, read `00_load.sql`, and attach the
  saved loading of that state read-only (Saved loading, below): what reading the view
  files in the order below and `refresh.sql` (Cache) leaves, built first when that state
  has none. The loading's own output is suppressed. When the settings declare layers, a
  module that matches two layers stops the build with the modules and their layers.
  `query QUERY` then runs `queries/QUERY.sql`, `sql
  FILE.sql` reads the file, `shell` leaves the CLI open with everything in place. A query
  whose header says "Needs the SCIP indexes" stops with a message when there is none, and
  one that says "Needs the jscpd reports" when a report is missing; every other query, and
  any `sql` file without those words, runs without them (the views are then empty).
  After the loading, `code-db` removes the cache files and saved loadings of other
  states, keeping the most recently used.
- **Where it runs.** In the default `FORMAT`, `markdown`, everything runs in the
  command's own process through the `duckdb` crate, and the command prints each result
  as the DuckDB CLI's markdown mode does (byte for byte, `docs/research/code-db-launcher-2026-10-29.md`);
  a SQL file may use the CLI's `.print` and `.read`, and no other dot command. Any other
  `FORMAT`, and `shell`, hand the same loading to the DuckDB 2.0.1 CLI (`DUCKDB_CLI`,
  default `~/.local/bin/duckdb2`) as a script, because the crate has no renderer for
  the CLI's other modes and no interactive session; `shell` writes the script to
  `REPO/target/code-db/shell-init-PID.sql` for `-init` and removes it on exit.
- **Variables**: `NAME=VALUE` sets a DuckDB variable before anything is read (a
  number, `true`, `false` or `NULL` as it is, anything else as a string, so
  `level=package` and `kind=function` need no quotes); `NAME:=EXPR` passes SQL text
  (`"exclude_patterns:=['src/*']"`), and overrides what the settings file sets.
  `memory_limit`, `threads` and `temp_limit` take `NAME=VALUE` only: they go into the
  limits rather than straight to DuckDB. `FORMAT` is the CLI's output mode (default
  `markdown`; `box`, `csv`, `json`, …) and `LIMIT` the number of rows `query` prints
  (it wraps the query in `SELECT * FROM (…) LIMIT n`; the query files stay as they are).
- **Errors** are one line saying what to do: no index or no jscpd report for a query
  that needs it (run `index`), an extension not built (`duckdb-ext/build.sh`), the CLI
  not found (`DUCKDB_CLI`), an indexer not found (`RUST_ANALYZER`, `SCIP_GO`), jscpd not installed (`JSCPD` overrides the refactor audit's
  pinned binary), a settings file that does not parse (with the line).

`check.py` (Check, below) is the tool for assertions and measurements.

## Names

The views name the two levels above a file by internal names: **package**, what a
manifest declares, versions and depends by (SCIP's `<package>`: a Cargo package, a Go
module), and **namespace**, a unit of namespacing and visibility (SCIP's Namespace
descriptor: a Rust module, a Go package), with everything built from them
(`package_edges`, `fan_in_packages`, `namespace_cycles`, `level := 'package'`, kind
`namespace`). A reader of one language sees that language's own
names instead (owner decision, 2026-10-30), which `lang/<language>.sql` gives in two rows
(`<language>_terms`):

| Internal | Rust | Go |
| --- | --- | --- |
| package | package | module |
| namespace | module | package |

A language's control constructs need no row: they are named in its own words throughout
(`unit_constructs`, Axes). `views/terms.sql` replaces all of a language's words at once (Go's swap package and namespace), each a whole `_`-separated word or its
plural (`try` never touches `entry_point`), in names and in the vocabulary
columns' values (`kind`, `level`, `status`, `reference_status`, `member_of`,
`unit_kind`). A vocabulary value whose word means something else elsewhere is not such a
word: Rust's `interface_member` is a trait's item, while the query `interface` is about
signatures. A language names those values by vocabulary instead
(`<language>_value_terms(vocabulary, internal, official)`, each value matched whole), and
only the columns holding that vocabulary show them (`member_of`; `status` for
`unit_reference_status.status` and `unit_quality.reference_status`):

| Vocabulary | Internal | Rust |
| --- | --- | --- |
| member_of | member | impl |
| member_of | implementation | trait_impl |
| member_of | interface_member | trait |
| status | implementation | trait_impl |
| status | interface_item | trait_item |

Go gives none: its own words are the internal ones. All of it is for one display language: `lang` when set, else the only language of
`files`. `code-db` shows everything in it: it reads the views up to `views/terms.sql` to
find the language, stops when a repository holds several and `lang=NAME` names none
(`lang` then keeps only that language's files, so a mixed repository is read one language
at a time), turns the command line's query name, parameter names and vocabulary values
into internal names (`code-db query REPO package_graph level=module` in a Go repository
is `namespace_graph` with `level := 'package'`), prints each query's result through
`display_select`, and creates the schema named after the language with every view under
its display name (`go.units` with `module` and `package` columns, `go.package_edges`,
`rust.module_edges`): what `sql` files and `shell` sessions query to see the language's
names. The view files themselves, read by another client, use the internal names, and so
does a DuckDB error shown by the CLI (the other `FORMAT`s and `shell`).

## Limits

`code-db` derives DuckDB's memory, thread and spill limits from the machine's state
each time it loads the views, so a query cannot use up the machine's memory: past the
limit DuckDB spills to disk or fails with an out-of-memory error instead. It passes the
results as the variables `memory_limit`, `threads`, `temp_limit` and `temp_directory`,
and `00_load.sql` applies them at every read; DuckDB computes nothing about its own
limits. Measurements are in `docs/research/code-db-limits-2026-10-27.md`.

| Setting | Derived value (`code-db`) | Override |
| --- | --- | --- |
| `memory_limit` | 60% of what the OS can give now (`MemAvailable` from `/proc/meminfo`); at most DuckDB's default (80% of physical memory, as DuckDB reports it); below 2 GB the command stops with a message. Without a readable `/proc/meminfo`, 60% of DuckDB's default | `memory_limit=4GB` |
| `threads` | the CPU count (DuckDB's default), at most one per GB of `memory_limit` | `threads=N` |
| `temp_directory` | `REPO/target/code-db/tmp` | `temp_directory=PATH` |
| `max_temp_directory_size` | 50% of the free space of the file system holding the spill directory (`statvfs`); DuckDB's default (90% of the available disk space) when that cannot be read | `temp_limit=1GB` |

`00_load.sql` takes the four variables as they are and, for each one left unset, keeps
DuckDB's default: a client that reads the SQL files without `code-db` gets DuckDB's
defaults (its spill directory is then `.tmp` in the working directory, the Horizon
checkout root), unless it sets the variables; `code-db limits REPO --json` prints them
(`check.py` takes them from there).

The 40% of available memory left outside `memory_limit` is for what DuckDB's limit does
not account: allocations inside extensions (the git and SCIP readers), the OS page
cache, other processes. Those allocations are not bounded by anything here, and neither
is the page cache. A repository on a `tmpfs` spills into memory.

`code-db` prints the chosen values as one line on stderr, for example

```
limits: memory 25.3 GB (60% of 42.2 GB available, /proc/meminfo), temp 29.1 GB (50% of 58.2 GB free), threads 24 (CPUs)
```

and passes the same line as the variable `limits`, which the last statement of
`00_load.sql` returns (another client sees it as the result of the `.read`, or, without
the variable, a line made of the settings in force). The line says which source each
value came from: an override names its variable, `/proc/meminfo unreadable` marks the
fallback, `free space unknown` marks DuckDB's default spill cap. `check.py` prints it
once per connection.

DuckDB refuses to change `temp_directory` once it has spilled into it, even to the same
path: in a CLI session that has spilled, a second `.read` of `00_load.sql` fails with
"Cannot switch temporary directory after the current one has been used" (start a new
session). `check.py` drops that one statement when re-reading the file on a connection
that already has the directory.

**External tools.** `code-db index` runs `jscpd.sh`, each `rust-analyzer scip` and each `scip-go index` under a
memory cap of 80% of `MemAvailable` (`tool_memory_max=SIZE` overrides it: a number with
an optional `K`, `M`, `G` or `T` suffix, base 1024). With `systemd-run --user` available
the cap is a cgroup (`--scope -p MemoryMax=… -p MemorySwapMax=0`): it bounds the resident
memory of all the tool's processes together, and the kernel kills the tool at the cap.
Otherwise it is `prlimit --as=…`, a limit on each process's address space, not its
resident memory: a process reserves more address space than it touches (rust-analyzer's
peak address space was 9.6 GB at 7.4 GB resident here), so the cap stops a tool earlier
than its resident size would, and each process of a tree has its own. A tool that
reaches it fails an allocation and aborts. Without either (macOS has neither), the
tools run unbounded and `code-db` says so. `code-db` prints the cap it chose, and a tool that fails is reported
with its exit status or signal and the cap; that workspace's previous index is kept.

The rest of this section is what `code-db` does, for other clients. Every client needs
DuckDB **2.0.1** (the extensions load only into that version), unsigned extensions
allowed, and the git_history and scip_index binaries built (`duckdb-ext/build.sh` builds
both). Run from the root of this Horizon checkout: `00_load.sql` loads both by paths
relative to it, and `views/clones.sql` and `refresh.sql` read
`duckdb-ext/sql/empty-jscpd-report.json` the same way. The analysed repository is a
variable and can be anywhere. The files are executed in this order:

```
duckdb-ext/sql/00_load.sql
duckdb-ext/sql/views/files.sql
duckdb-ext/sql/views/scip.sql
duckdb-ext/sql/lang/rust.sql
duckdb-ext/sql/lang/go.sql
duckdb-ext/sql/views/terms.sql
duckdb-ext/sql/views/units.sql
duckdb-ext/sql/views/graph.sql
duckdb-ext/sql/views/clones.sql
duckdb-ext/sql/views/quality.sql
duckdb-ext/sql/refresh.sql      (optional: the cache)
```

Every file can be read whether or not the indexes and reports exist: `00_load.sql`
lists the ones that do (`scip_indexes`, `clone_reports`), and the views over an empty
list are empty. Only `00_load.sql` (the file snapshot from `git_tracked_files` and the two
lists) and `refresh.sql` read a source when they are executed.

DuckDB CLI 2.0.1 (here `~/.local/bin/duckdb2`; the system `duckdb` is 1.5.0 and refuses
the extensions; on macOS, Homebrew's `duckdb` is 2.0.1):

```sh
duckdb2 -unsigned -cmd "SET VARIABLE repo = '$PWD'"
```
```
.read duckdb-ext/sql/00_load.sql
.read duckdb-ext/sql/views/files.sql
.read duckdb-ext/sql/views/scip.sql
.read duckdb-ext/sql/lang/rust.sql
.read duckdb-ext/sql/lang/go.sql
.read duckdb-ext/sql/views/terms.sql
.read duckdb-ext/sql/views/units.sql
.read duckdb-ext/sql/views/graph.sql
.read duckdb-ext/sql/views/clones.sql
.read duckdb-ext/sql/views/quality.sql
.read duckdb-ext/sql/refresh.sql
SET VARIABLE level = 'package';
.read duckdb-ext/sql/queries/size.sql
```

When stdout is not a terminal and `AI_AGENT` is set, the 2.0.1 CLI switches to an "agent
mode" with Markdown tables; `-no-agent` turns it off. The CLI goes on after a failing
statement unless started with `-bail` (or after `.bail on`); the checks in `refresh.sql`
stop the file only then.

## Settings file

Judgment that depends on the analysed repository (what is out of scope, what counts as
a test, which namespace dependencies are intended) lives in that repository's
`.code-db.toml`, at its root, not in the views (owner decision 2026-10-29). `code-db`
reads it with the `toml` crate and hands DuckDB the values; without the file everything
has its default. Every entry needs a `reason`, so that a later reader knows why it is
there; an unknown key, a missing `reason`, a layer named twice or a `may_depend_on`
naming no declared layer is an error that names the key and the line.

```toml
[scope]
exclude = [ { path = "experiments/**", reason = "spikes, not product code" } ]

[tests]
paths = [ { path = "**/*.test.rs", reason = "..." } ]       # extra test files
extra_attributes = [ { name = "my_test", reason = "..." } ] # extra test attribute names

[[layers]]
name = "board"
modules = ["crates/horizon-agentd/src/board_flow/**"]
reason = "..."
[[layers]]
name = "session"
modules = ["crates/horizon-agentd/src/session/**"]
may_depend_on = ["board"]
reason = "..."
```

Every pattern (`scope.exclude`, `tests.paths`, a layer's `modules`/`packages`) matches a
repository-relative path, or a namespace, whole (`path_glob`, `00_load.sql`): `*` and `?`
stay within one path segment, `**` matches anything, `**/` any number of whole directories
(none included), `[...]` and `[!...]` a character class (owner decision 2026-11-02: with
SQL's GLOB, `*` crossed `/`, so `go/*/X/*` also took a nested `X` directory and a layer
had to list each module's). `src/*.rs` is the files of `src/`; `src/**` everything below
it; `**/*.test.rs` such a file anywhere.

| Key | Becomes | Read by |
| --- | --- | --- |
| `scope.exclude[].path` | the variable `exclude_patterns` | `00_load.sql` (`is_source_file`): the files, so also the units, the graph and what `index` hands jscpd |
| `tests.paths[].path` | the variable `extra_test_paths`, added to Rust's own path rules | `derived_units` (`is_test`) |
| `tests.extra_attributes[].name` | the variable `extra_test_attributes`, added to the attributes whose name ends in `test` and `cfg(test)` | `derived_units` (`is_test`) |
| `[[layers]]` `name`, `modules` (Rust's word; `packages` for Go) | the table `config_layers(name, namespace_pattern)`, one row per pattern | `namespace_layer_matches`, `namespace_layers` (`views/graph.sql`) |
| `[[layers]]` `may_depend_on` | the table `config_layer_deps(name, may_depend_on)` | `graph_layer_violation`, `namespace_layer_violations`, the queries `layer_violations` and `namespace_cycles` |

A namespace (`namespaces.namespace`: a file's path, or `<path>::<name>` for an inline `mod` block)
is in a layer when it matches one of the layer's patterns, so `src/model.rs*` covers
`src/model.rs` and its inline modules (`::` is no `/`); a Go package's namespace is its
directory. A namespace in no layer is
unconstrained; a namespace that matches two layers is an error (`code-db` reports it before
any query, and `namespace_layers` fails on it). An edge goes against the layers when both
ends are in layers, the layers differ and the source layer's `may_depend_on` does not
name the target's (`may_depend_on` is not transitive). The variables and tables are set
before `00_load.sql` is read, which creates the two tables empty when they do not exist;
a `NAME=VALUE` on the command line overrides a variable the file sets. The cache's key
includes the two test variables.

Not settings, and derived instead (owner decisions): which types are contracts shared
across the language's visibility boundary (`contract_candidate`, a type referenced from at
least `min_packages` other packages in Rust, `min_namespaces` other namespaces — Go
packages — in Go, a query parameter) and which duplicates are intended copies
(`conversion_pair`, two types joined by a conversion impl).

## Files

`views/files.sql` lists the source files (`files`) and reads their text (`sources`,
`source_lines`) and their syntax trees:

- **`file_ast(file_id, node_id, type, semantic_type, flags, name, qualified_name,
  signature_type, parameters, modifiers, annotations, receiver, language, start_line,
  end_line, start_column, end_column, start_byte, end_byte, parent_id, depth,
  sibling_index, children_count, descendant_count, scope)`**: every source file's
  complete tree-sitter tree, one row per node, as sitting_duck's `read_ast` gives it with
  `source := 'full'` (lines, columns in UTF-8 bytes as SCIP's, byte offsets), without
  `file_path` and `peek`. `node_id` is the pre-order position in the file's tree (the
  root `source_file` is 0; descendants are `node_id + 1 .. node_id + descendant_count`).
  Read live by default; `refresh.sql` keeps it per content id (Cache). sitting_duck's
  readings are of the node in its file: `modifiers` of an item there can hold attributes
  of the items before it (the record above has examples); no view reads them.

## SCIP

`views/scip.sql` reads every index of `scip_indexes` (default: the `*.scip` files of
`<repo>/target/code-db/scip/`, sorted, listed when `00_load.sql` is read). The scip_index
functions take the list and read the indexes in order, each row carrying its index's
path; an index's documents are relative to its project root, which
`scip_index_roots` turns into a repository-relative prefix from the index's metadata
(`project_root`), so that every document is a repository path. The workspaces of this
repository share no document (measured: each index lists only its own workspace's
files).

- **`scip_index_occurrences`, `scip_index_symbols`, `scip_index_relationships`,
  `scip_index_metadata`** are `read_scip`, `read_scip_symbols`,
  `read_scip_relationships` and `read_scip_metadata` as they come
  (`../README.md`): 0-based lines and characters, raw `local N` symbols, documents
  relative to the index's project root, plus `index_path`.
- **`scip_index_roots(index_path, project_root, prefix)`**: each index's root as a
  directory of the repository (`''` for the root; NULL outside `repo`).
- **`scip_occurrences(file_id, document, symbol, start_line, start_column, end_line,
  end_column, is_definition, is_reference, enclosing_start_line, enclosing_start_column,
  enclosing_end_line, enclosing_end_column)`**: lines 1-based and inclusive, columns
  1-based with the end the column after the last character, in the unit of the
  document's position encoding (UTF-8 bytes for rust-analyzer). `file_id` is `document`
  joined to `files.path`, NULL for a document that is not a source file (an excluded
  file). `document` has its `.` and `..` resolved (`normalized_path`), so a document
  outside the repository starts with `../`: scip-go indexes the test main `go test`
  generates and cgo's generated copies in Go's build cache, named relative to the module
  (`sub/../../…/go-build/…`). `local N` symbols are qualified as `local N <document>`. `is_reference` is `NOT
  is_definition`: rust-analyzer 1.99.1 sets no role bit but Definition (the Test and
  Generated bits are never set, so tests are found from the text, Units).
- **`scip_symbols(document, symbol, kind, display_name, documentation, signature)`**:
  `read_scip_symbols` with the same document and local naming; `signature` is the text of
  `signature_documentation` (the declaration's head: visibility, `fn`, parameters, return
  type, `where` clause; no attributes); `document` is NULL for an external symbol. A
  non-local symbol can be listed under several documents (a package's `crate/` symbol
  under each target's root file), one row per listing.
- **`scip_relationships(document, symbol, related_symbol, is_reference,
  is_implementation, is_type_definition, is_definition)`**: `read_scip_relationships`
  with the same document and local naming (a local symbol at either end). Only the
  language layers' type facts read it, while the cache is built, so it has no copy.
- `scip_document_occurrences` and `scip_document_symbols` are the same rows without
  `file_id`.

## Units

`views/units.sql` defines `units` from the definition occurrences (the recommended form
the owner accepted on 2026-10-29: 「scipは推奨の形で導入しましょう」). Which definitions
are units and what their columns hold is language knowledge, kept in one view per
language under `lang/` (`rust_units` in `lang/rust.sql`, `go_units` in `lang/go.sql`),
each over its language's files (`files.language`); `derived_units` takes their union and
does what is the same for every language: `unit_id`, `parent_unit_id`, `loc` and the
propagation of `is_test` to the units inside a test (each language's view gives
`test_by_rule`, the units its rules make tests by themselves). A file whose language has
no view has no units. The columns' neutral meanings are in the file's header; Rust's
reading of them, then Go's:

- **What is a unit (Rust).** One per definition occurrence of a non-local symbol in a source
  file whose SCIP kind maps to a unit kind: Function → `function`; Method, StaticMethod,
  TraitMethod → `method`; Struct, Enum, Union, TypeAlias, Trait, AssociatedType → `type`;
  Module → `namespace`; Macro → `macro`; Constant, StaticVariable → `constant`. Fields, enum
  variants, parameters and locals are not units; their occurrences belong to the unit
  containing them. Impl blocks are not units (rust-analyzer gives them no symbol); their
  members carry them in their descriptors, `…impl#[Type]m().` and
  `…impl#[Type][Trait]m().`, which `rust_unit_rows` reads (the type's and the trait's
  written names and the impl's header line) and `rust_type_facts` resolves (below).
  `member_of` is `member` for an inherent impl's members, `implementation` for a trait
  impl's, `interface_member` for a trait's own items. A `mod x;` declaration is a
  reference, not a unit; file modules (`is_file_unit`, rust-analyzer's whole-file
  definition) and inline modules are. Code rust-analyzer does not see (an inactive cfg,
  a file outside every workspace, such as a script's fixture) has no units; its file is
  still in `files`.
- **Ranges** are `enclosing_range` (leading doc comments and attributes included; a plain
  `//` comment above an item is not, and belongs to the enclosing unit), with the name's
  position as `name_line`/`name_column`. `parent_unit_id` is the innermost other unit
  whose range contains the unit's; units with the same range (several items one macro
  call defines) are siblings. `unit_id` orders units by file, then range start, the longer
  range first, so the innermost unit containing a position is the containing one with the
  greatest `unit_id`.
- **Names.** `package` is the SCIP package (the Cargo package); `name` the display name (the package for a
  crate root); `qualified_name` the descriptors below the file's own module, `.`-joined:
  `Type.m`, `Trait for Type.m`, `tests.f`. Items inside a function body do not name the
  function (SCIP's descriptors do not), so two such items of one file can share a
  qualified name; `symbol` is unique.
- **`loc`** counts the non-blank lines of the range (an enclosing unit counts what it
  contains). **`visibility`** is the signature's leading `pub`, `pub(crate)`, `pub(super)`
  or `pub(in …)`, else `private`, and NULL for a trait's items and a trait impl's
  members (they take the trait's). **`parameters`** counts a function's or method's
  parameters, `self` included, at the signature's outermost bracket depth. **`has_doc`**
  is whether the symbol has documentation; NULL for a trait impl's members, to which
  rust-analyzer gives the trait item's documentation.
- **`is_test`**: the file matches a test path (`tests/` directories, `tests.rs`,
  `*_tests.rs`, `test_*.rs`, or `extra_test_paths`); or a line of the unit's lead (its
  range from the start to the name, comment lines skipped; not a file module's, whose
  line 1 belongs to the file's first item) holds an attribute whose last
  path segment ends in `test` (`#[test]`, `#[tokio::test]`, `#[rstest]`), one named in
  `extra_test_attributes`, or `#[cfg(test)]`/`#[cfg(all(…test…))]`; or, for a file
  module, the file holds `#![cfg(test)]` or its `mod x;` declaration is led by
  `#[cfg(test)]`/`#[cfg(all(…test…))]` (`src/preview/e2e.rs`, declared
  `#[cfg(all(test, not(target_family = "wasm")))] mod e2e;`; the occurrence on the
  declared name, not the crate root a `pub(crate)` names); or the unit is a member of an impl whose header
  line is led by `#[cfg(test)]` (the header: the nearest line above the member starting
  an `impl` that names the impl's type, outside the bodies of other functions); or a unit
  containing it is a test.
- **Go** (`lang/go.sql`, over scip-go 0.2.7's index;
  `docs/research/code-db-go-2026-10-30.md`). Function → `function`; Method,
  MethodSpecification (an interface's method) → `method`; Type, Struct, Interface,
  TypeAlias → `type`; Package → `file`; Constant and a package-level Variable →
  `constant`. Struct fields and everything inside a function body (scip-go's `local N`
  symbols) are not units, nor the parameters and variables of a function literal in a
  package-level `var` (scip-go names them after the `var`, `…/hooks:n.`, one symbol for
  every `n` of it). Every file is a file unit of kind `file`, not a namespace:
  scip-go defines the package at each file's `package` clause, and the unit's range is the
  file's whole syntax tree. The namespace is the file's directory, the Go package
  (`go_file_namespaces`: `.` for the root), which spans its files; `namespace_path` is the
  directory, so a package is an ancestor of the packages below it. A `_test.go` file of
  an external test package (`package x_test`) is a package of its own, `<directory>_test`,
  with the directory's `namespace_path`: its edges to the package it tests are nested, and
  an external test importing a package that imports the tested one makes no cycle. A file unit's own symbol, the package's, belongs to no unit
  (`symbol_units`), so a reference to the package counts for none of its files.
  scip-go gives only functions and methods an `enclosing_range` (from `func` to the
  closing brace, the doc comment not included); every other range comes from the
  syntax tree: the spec that declares the name (`type_spec`, `type_alias`, `const_spec`,
  `var_spec`), or its whole declaration when the declaration holds that spec only, and an
  interface's `method_elem`. A method is `member_of` `member`, and its receiver type is
  its 'member' fact in `go_type_facts` (the method's symbol without its last
  descriptor); an interface's method is `interface_member`.
  `package` is the Go module (scip-go's package name); `qualified_name` is below the Go
  package (`T.M`). `visibility` is `pub` for an exported name (an upper-case first
  letter), else `private`, NULL for an interface's method and a file unit.
  `parameters` counts each name of the signature's parameter list (`a, b int` is two),
  the receiver included as Rust's `self` is. `has_doc` is the doc comment; a package's is
  its package comment in any file, so all its file units have it. `is_test`: the file
  is a `*_test.go` file or matches `extra_test_paths` (`extra_test_attributes` has no
  Go meaning). The Go files' trees are read by `go_file_ast`, which hands `read_ast`
  only them: a repository without Go files parses nothing for Go. Complexity counts Go's
  constructs in Go's words (`go_control_nodes`): `if` and `else_if` (an `if_statement`
  whose parent is one), `switch` (expression and type switches), `select`, `case` (each
  one decision, the default none: a switch is not exhaustive), `for` (with a clause),
  `while` (a condition only), `loop` (`for {}`, no decision), `and`, `or`, `goto`,
  `return`, `break`, `continue`, `func_literal`.
  Two limits of scip-go 0.2.7 (owner decision 2026-11-02: kept as limits). A file that
  imports `"C"` has no units: scip-go indexes cgo's generated copy in Go's build cache
  instead (a document outside the repository, matching no file; its lines are already
  the original's through cgo's `//line` directives, only the path differs), and with
  `CGO_ENABLED=0` the file is left out of the build; references to its functions from
  other files belong to no unit, and its own references, being outside the repository,
  make nothing `referenced`. Modules joined by a `replace` directive rather than a
  `go.work` are indexed apart and agree on the version, but scip-go names an interface's
  method from another module `I#M().`, while the defining module's index names it
  `I#M.`, so references to it and `implements_member` facts across them resolve to no
  unit.
- **`unit_ast`**: every unit's syntax tree, one row per node: the nodes of its file's
  tree (`file_ast`, Files below) inside the unit's range, compared by line and column; a
  file module's tree is its file's whole tree, and an enclosing unit's tree holds what it
  contains. The top of a unit's tree is the run of sibling nodes its range covers (leading
  doc comments and attributes are siblings of the item in tree-sitter), at depth 0.
  `node_id`, `parent_id` and the `scope_*` columns are the file tree's node ids; lines
  are relative to the unit and absolute in the file, columns and bytes the file's.
  Nothing is filtered: what counts is decided in the queries (`unit_complexity`). Macro
  arguments and `macro_rules!` bodies are token trees. Parsing each unit's text alone
  (the previous shape, `docs/research/code-db-unit-ast-2026-10-29.md`) gave the same
  trees but for the alone parse's `source_file` root and six trailing comments on a
  constant's line; the comparison and measurements are in
  `docs/research/code-db-file-ast-cache-2026-10-30.md`.

## Graph

`views/graph.sql` derives edges from the units and the occurrences.

- **Locating an occurrence.** An occurrence belongs to the innermost unit whose range
  (lines and columns) contains its start. Every indexed file has its file module, so a
  `use` declaration or a file-level macro call belongs to the file module.
- **`unit_occurrences(file_id, symbol, start_line, start_column, end_line, end_column,
  is_definition, is_local, unit_id)`**.
- **`occurrence_ast(file_id, symbol, start_line, start_column, end_line, end_column,
  is_definition, is_local, unit_id, node_id, type, ancestor_ids, ancestor_types)`**: each
  row of `unit_occurrences` (its columns are the key) with its place in the file's tree
  (`file_ast`): `node_id` and `type` the innermost node containing the occurrence's range
  (the deepest node starting where it starts and ending at or after its end, an identifier
  token mostly; else the deepest node containing it, as for an overloaded operator, whose
  range rust-analyzer gives as the space beside it), and `ancestor_ids`/`ancestor_types`
  that node's ancestors from its parent outwards, up to the last one inside the
  occurrence's unit's range (to the file's root for a file unit). Types are the grammar's
  raw strings: what a context means (a match arm's pattern, an argument, ...) is decided
  in the query. A match arm's pattern and its guard are both under one `match_pattern`, the
  pattern its first child (`sibling_index` 0 in `file_ast`). Inside a macro invocation the
  chain is `token_tree` nodes up to the `macro_invocation`: rust-analyzer still places the
  occurrences in `vec![...]` or `assert!(...)` on their identifier tokens, but the tree has
  no expression or pattern structure there (a `matches!` pattern is tokens too). Cached
  (Cache): computing it takes about 3 s on this repository (320,016 occurrences, 2.3 M
  ancestor entries), a full scan of the copy 0.6 s with the loading.
- **`symbol_units(symbol, unit_id, ambiguous)`**: the unit a symbol's definition belongs
  to: the unit it defines when it is a unit, else the unit containing the definition (a
  field to its type). A module's own symbol has none: a reference to a module is a path
  segment, an import or a `mod x;`, not a dependency on its code. `ambiguous`: the symbol
  has several definitions in different units (rust-analyzer names symbols by package, not
  target).
- **`unit_references(src_unit_id, dst_unit_id, symbol, occurrences, ambiguous,
  src_is_test, dst_is_test)`** and **`unit_edges(src_unit_id, dst_unit_id, symbols,
  occurrences, is_self, ambiguous, src_is_test, dst_is_test)`**.
- **`unit_contains`, `unit_ancestors(unit_id, ancestor_id, depth)`**.
- **Types**: **`type_facts(fact, file_id, symbol, name_line, name_column, to_file_id,
  to_symbol, to_name_line, to_name_column, to_name)`**, what each language says about
  types (`<language>_type_facts`), each end a definition occurrence: `member` (a member
  and its type), `implements` (a type and an interface it implements),
  `implements_member` (a member and the interface's member it implements), `converts` (a
  type and the name of a type it converts from or into). The language layer keys them
  by definition occurrence because it is read before `units`.
  **`type_fact_units(fact, unit_id, to_unit_id, to_name)`** puts units at both ends (NULL
  where none: unresolved, external); **`unit_owner_types(unit_id, type_unit_id)`** is the
  type of a unit's nearest ancestor-or-self member, **`type_interfaces(type_unit_id,
  interface_unit_id)`**, **`member_implementations(unit_id, interface_member_unit_id)`**,
  **`type_conversions(type_unit_id, to_name)`**. Rust (`rust_type_facts`): an impl is its
  members' descriptor key, file and header line; its type and trait parts resolve to type
  units by their bare name: the candidate referenced on the header line, else the only one
  in the file, the package, the repository; none when there is none or several (external
  traits such as `From`). A trait impl's member implements the trait's item of its name;
  `converts` comes from `From`, `Into`, `TryFrom` and `TryInto` impls. On this repository
  1,763 of 1,772 members' types resolve; 84 of 320 trait impl members reach a trait item
  (the rest: traits outside the index or unresolved). Go (`go_type_facts`): a method's
  receiver type (its symbol without the last descriptor); `implements` and
  `implements_member` from scip-go's implementation relationships (`scip_relationships`:
  a type to each interface it implements, a method to the interface's method), a
  member's interface member NULL when the interface is outside the index
  (`fmt.Stringer`); Go declares no conversions.
- **`type_parts(type_unit_id, symbol, name, part)`**: each type's parts, which are not
  units, as each language gives them (`<language>_type_parts`, keyed by definition
  occurrence like the type facts, with the type's definition occurrence): `part` is
  `field` (a struct's or union's field) or `variant` (an enum's variant), the words Rust
  and Go use too, so no `<language>_value_terms` row names them. A part's `symbol` is what
  `unit_references` names when a unit uses the field or the variant (its `dst_unit_id`
  is the type), so a type's cohesion or a unit's reach into an enum's variants is a join
  on it. Rust (`rust_type_parts`): SCIP's Field and EnumMember, each placed at the
  definition of its symbol without the last descriptor, in its file and containing its
  name; a variant's own fields have no row, nor a tuple struct's positional fields
  (rust-analyzer gives them a symbol but no definition occurrence, so their uses reach no
  unit either). Go (`go_type_parts`): Field, placed at the definition of its symbol
  without the last descriptor in its file; Go has no variants. A part whose type has no
  unit (a type a macro writes, a struct type written inside another declaration) is left
  out.
- **`field_accesses(unit_id, type_unit_id, symbol, name, file_id, start_line,
  start_column, access)`**: every reference occurrence of a type's field (`type_parts`,
  part `field`), in the unit it sits in, with what it does to the field: `write` or
  `construct` where its place in the syntax tree (`occurrence_ast`) matches one of its
  language's `field_access_contexts`, else `read`; NULL for a language that gives no
  contexts. A field no production occurrence reads is a candidate for removal; one no
  occurrence writes is set only where its type is constructed. Not cached: about half a
  second over this repository beyond loading.
- **`field_access_contexts(language, access, chain, child_at)`**: each language's syntax
  for a written or constructed field (`<language>_field_access_contexts`): `chain` is
  the occurrence's ancestor node types from its parent outwards, and `child_at`, when
  set, names the ancestor in `chain` (1-based) that must be its parent's first child --
  an assignment's left side. Rust (`rust_field_access_contexts`): a field expression on
  the left of `=` or a compound assignment is `write`, a field initializer or a
  shorthand one in a struct expression is `construct`; a mutation through a method call
  (`x.f.push(..)`) or a `&mut x.f` borrow reads as `read`. Go (`go_field_access_contexts`):
  none yet.
- **`file_namespaces(file_id, namespace, namespace_path)`**: each source file's
  namespace as its language places it (`<language>_file_namespaces`): a Rust file is its
  own, named by its path and placed by the file-module convention (a crate root and
  `mod.rs` are their directory, another file its path without `.rs`; not by the
  descriptors: SCIP names every target's root `crate/`, which would make an integration
  test's root an ancestor of every library module); a Go file belongs to its directory's
  package.
- **`namespaces(namespace, file_id, namespace_unit_id, package, namespace_path)`** and
  **`unit_namespace(unit_id, namespace, namespace_unit_id, file_id, package, namespace_path)`**: every
  namespace of an indexed file, and every namespace unit inside a file (an inline module
  `<file's namespace>::<names>`, below its file's `namespace_path`); `file_id` and
  `namespace_unit_id` are NULL for a namespace of several files (a Go package). A unit
  belongs to its nearest ancestor-or-self namespace unit, else its file's namespace.
- **`namespace_edges(src_namespace, dst_namespace, src_package, dst_package, unit_edges, occurrences,
  test_unit_edges, ambiguous_unit_edges, nested_namespaces, same_type_unit_edges)`**,
  **`package_edges`**, **`namespace_cycle_edges`**, **`namespace_cycles(cycle, package, namespaces,
  members, edges, unit_edges, occurrences)`**, **`package_cycles`**: as before the rebuild,
  over these units. `nested_namespaces` marks an edge between a namespace and its ancestor or
  descendant; `same_type_unit_edges` counts the unit edges whose ends lie in members of
  one type (`unit_owner_types`). Cycles leave out both kinds of structural edge unless `cycle_edges := 'raw'`.
- **Layers**: `namespace_layer_matches`, `namespace_layers`, `graph_layer_violation`,
  `namespace_layer_violations` (Settings file).

Accepted limitations: `local` symbols are excluded; a call through a generic bound or
`dyn` resolves to the trait's method, not an impl's (a call on a concrete type reaches
the impl's); occurrences inside macro invocations are the ones rust-analyzer maps back
through the expansion, and references inside `macro_rules!` bodies have none.

## Axes

`views/clones.sql` and `views/quality.sql` hold the per-unit facts of the axes; each
query asks one axis's question. Every query's header states the question, the rows, the
evidence (the strength the axes record gives, §5) and the judgment it takes from the
settings file.

| Axis (axes record) | Query | Per-unit facts | Evidence |
| --- | --- | --- | --- |
| size (§3.1, §3.2) | `size` (`level` unit, file, package) | `loc` | medium |
| duplication (§3.5) | `duplication` (pairs, `conversion_pair`) | `unit_clones` | medium |
| coupling (§3.6) | `coupling` (`level` unit, file, namespace, package; `contract_candidate`, `min_packages`/`min_namespaces`), `namespace_graph` | `unit_fan_in`, `unit_fan_out` | medium |
| independence (§3.8) | `namespace_cycles` (`violating_edges`), `layer_violations` | namespace of the unit, its cycle and layer | weak |
| interface (§3.4) | `interface` (parameters, visibility), `public_surface` (per unit of the visibility boundary) | `visibility`, `parameters` | weak |
| intent, mechanical part (§3.15, §3.18) | `intent` | `has_doc`, `unit_debt_markers` | weak to none |
| complexity and nesting (§3.3) | `complexity` | `unit_complexity` (`decisions`, `max_nesting`) | weak to medium |
| unreferenced definitions (§3.16) | `unreferenced` | `unit_reference_status` | weak |

- **`clone_report_pairs(report_pair_id, source, file_a, start_line_a, end_line_a, file_b,
  start_line_b, end_line_b, tokens, lines)`**: jscpd's duplicates as the reports of
  `clone_reports` give them (`index` runs jscpd over the files of `files`), read with a
  fixed schema; the list always includes `empty-jscpd-report.json`, so the view exists
  without reports. A report is one JSON object, which `read_json` refuses past its
  `maximum_object_size`; the limit is the largest report's size (`clone_report_bytes`,
  `00_load.sql`), as a repository of a million lines writes reports of 100 MB. **`clone_pairs(pair_id, sources, report_pairs, file_a, start_line_a,
  end_line_a, file_b, start_line_b, end_line_b, tokens, lines)`**: the pairs the queries
  read. A duplicate whose two fragments lie in one file and share a line is dropped (a
  run of similar lines matching itself a few lines lower); two fragments of one file
  that do not overlap stay. An `exact` duplicate whose fragments overlap a `normalized`
  one's on both sides joins the one it shares the most lines with, so that the same two
  places are one pair; duplicates of one report are not merged with each other. A
  merged pair has the union of the ranges on each side and the largest `tokens` and
  `lines`; `sources` lists the reports that found it, `report_pairs` its duplicates.
  **`clone_sides(pair_id, side, file_id, start_line, end_line, unit_id)`**: each fragment
  with the innermost unit containing all its lines.
- **`unit_scope(unit_id, member_unit_id)`**: what a unit stands for when coupling is
  counted: itself, what it contains, and for a type its members (`member` facts).
  **`unit_fan_in(unit_id, fan_in_files, fan_in_namespaces, fan_in_packages, fan_in_units,
  reference_occurrences)`**: the files, namespaces and packages other than its own, and the
  units outside its scope, that reference a symbol belonging to its scope; a namespace unit,
  only the references naming its own symbol as its language reads them
  (`namespace_references`, from `<language>_namespace_references`: for Rust the path
  segments, not `crate`, `super`, `self`, `pub(crate)`, `pub(super)`, a `pub(in …)` path or
  the `mod a;` declaration, told apart by the source text, a package's crate-root symbol
  counting for its `src/lib.rs`; none for Go, whose file units own no symbol). What a file
  or a namespace contains is summed by `coupling`'s file and namespace levels.
  **`unit_fan_out(unit_id, fan_out_files, fan_out_namespaces, fan_out_packages,
  fan_out_units)`**: the same for what its scope references.
- **The visibility boundary** (`views/terms.sql`, `visibility_boundary()`, from
  `<language>_visibility_boundary`): the level whose outside a language's public names
  open, Rust's `pub` the package's, Go's exported names the namespace's (the Go package's).
  `public_surface` groups by it (`namespace` is NULL at the package boundary; `used_outside`,
  `pub_unused_outside` and `outside_users` count across it), `intent` and `interface`
  filter and order by the fan-in across it (both fan-ins are shown), and `coupling`'s
  `contract_candidate` takes its threshold from `min_packages` or `min_namespaces`.
- **`unit_reference_status(unit_id, references, status)`**: the reference occurrences of
  the unit's own symbol anywhere in the repository (an excluded file's included; not a
  document outside it: the test main `go test` generates references every test), and `referenced`, `unreferenced`, or why it is
  structurally unreferenced: `test`, `implementation` (a member implementing an
  interface's, `member_implementations`), the unit's `entry` as its language
  gives it in `units` (`entry_point`: Rust's and Go's `main`, Go's `init`; `root`: a
  Rust crate root, a file of Go's `package main`), `interface_item` (`member_of`
  `interface_member`).
- **`unit_debt_markers(unit_id, debt_lines)`**: lines with `TODO` or `FIXME`, each counted
  for its innermost unit.
- **`unit_clones(unit_id, clone_pairs, exact_pairs, normalized_pairs)`**: a pair both
  reports found counts in both report columns.
- **`unit_own_ast`**: the nodes of `unit_ast` that are the unit's own, without those whose
  lines lie inside a unit nested in it (innermost attribution, as `unit_occurrences`).
  **`unit_constructs(unit_id, construct, count)`**: how many of each control construct
  the own nodes hold, as each language classifies its tree's nodes and in its own words
  (`control_nodes`, from `<language>_control_nodes`: the construct, its McCabe weight,
  whether it opens a nesting level, and its group of alternatives; Rust's `match`, `arm`,
  `guard`, `try`, `let_else`, `closure`, Go's `switch`, `select`, `case`, `goto`,
  `func_literal`, and both languages' `if`, `else_if`, the loops, `and`, `or`, `return`,
  `break`, `continue`). The common views know no construct's name: the `complexity`
  query pivots these rows into one `<construct>_count` column per construct its rows
  hold. **`unit_complexity(unit_id, decisions, max_nesting)`**: `decisions` is
  McCabe's decision points (a function's cyclomatic number is `decisions + 1`): the
  weights summed, less one per group of alternatives (a Rust match's arms but one
  decide; no bare `loop`; closures add no entry), and `max_nesting` the constructs that
  open a level open at once (an `else if` opens none). The language files' comments
  have the rules.
- **`unit_quality`**: one row per unit with the per-unit columns of every axis side by
  side (identity, `loc`, `decisions` and `max_nesting`, clone counts, fan-in and fan-out, the namespace's cycle and layer,
  visibility and parameters, `has_doc` and `debt_lines`, references and their status). It
  combines nothing: there is no score.

Other queries: `unit_dependencies` (a unit's references and referrers up to `depth`).

Deferred: an exhaustive-`match` check.

## Cache

`refresh.sql` materializes the derived layers and points their views at the copies;
every other view and every query keeps its text. Materialization is only a cache: the
views compute the same rows live (`check.py refresh` compares them).

- **Syntax trees.** `file_ast` is kept across input states, per file content:
  `<cache_dir>/ast-<md5 of the syntax key>.duckdb` (attached as `ast_cache`, the key the
  loaded sitting_duck version and the table's layout version) holds `read_ast`'s rows of
  every content id (`blob_id`) parsed so far. Each read drops the rows of content ids no
  longer in `files`, passes `read_ast` only the files whose content id it does not hold
  (one path per content id; a new file is created from all of them), stops when a file
  then has no tree, and points `file_ast` at the table; `unit_ast` stays a view over it.
  `ast_cache.parses(key, parsed_at, files_parsed, nodes_parsed, blobs_dropped, seconds)`
  records each read that parsed or dropped something, and the last result of
  `refresh.sql` gives the same three counts of its own read.
- **Key** of the other layers. `repo`, the file snapshot (paths and content ids, taken
  again), each SCIP index's and jscpd report's path and content hash, the two test variables, the loaded
  sitting_duck version, and the text of every view and macro.
  The copies of one key are the file `<cache_dir>/<md5 of the key>.duckdb` (default
  `<repo>/target/code-db/cache/`, which must exist; `code-db` creates it), attached as
  `cache`. A file that exists already holds its layers (each is created whole), so a
  read with an unchanged state only attaches it; any change of the key builds a new file
  from scratch. `code-db` removes the files of other keys after a read, and the
  `ast-*.duckdb` files of other syntax keys.
- **Layers**, in order, each built from the copies before it: `scip_occurrences`,
  `scip_symbols`, `units`, `unit_occurrences`, `occurrence_ast`, `symbol_units`, `unit_references`,
  `unit_edges`, `unit_ancestors`, `type_fact_units`, `unit_owner_types`, `type_parts`, `namespaces`,
  `unit_namespace`, `namespace_edges`, `unit_scope`, `unit_fan_in`, `unit_fan_out`,
  `unit_reference_status`, `unit_debt_markers`, `unit_constructs`, `unit_complexity`,
  `clone_pairs`, `clone_sides`. Views that read a query variable or the settings' tables
  (cycles, layers) stay live, over the copies. `clone_pairs` is copied because a plan
  reading it twice (directly and through `clone_sides`, as `duplication` does) ran out of
  memory on a repository with 58,534 pairs. `occurrence_ast` is copied because a query
  over it took about 3 s live; no other layer reads it.
- **Measured** on this repository (`docs/research/code-db-file-ast-cache-2026-10-30.md`
  has the runs): a cold build, syntax trees included, takes 2.0–2.2 s (`read_ast` over
  537 files into 1.58 M nodes in 0.7–0.8 s of it; peak RSS 1.6 GB; the trees' file is
  80–83 MiB on disk, 42 MiB of it in use, the other layers' 21 MiB); after an edit of one
  file the read takes 1.2–1.7 s (0.07–0.10 s of it parsing that file, the rest the other
  layers' new key), with nothing changed 0.12–0.17 s. With the copies, `unit_quality`
  takes 0.13–0.15 s instead of 16–19 s live, and each query at most 0.25 s (live: 0.4–19
  s, peak RSS up to 7.7 GB); a `code-db query` process spends 1–3.5 s loading (the file
  snapshot twice, the key's index hash).
- Read it once per session after the view files; reading it again needs the view files
  first (it refuses while the views read a cache).

### Saved loading

`code-db` does not read the view files on every command: defining them live costs
seconds, since DuckDB binds each view through every view below it (on this repository
`unit_quality`'s definition alone took 4.2 s live and 25 ms over the copies, and a
command that only ran `SELECT 1` took 12.5 s, against 1–3.5 s when the measurement above
was taken). It keeps the database the loading leaves, as a file per state of what
shapes it, and attaches it (`../code-db/src/saved.rs`; owner decision of 2026-11-03,
`docs/code-database-design.md`). Other clients, and `check.py`, read the view files and
`refresh.sql` as before.

- **Key**: the text of every view file and `refresh.sql`; the values of the variables
  those files read, but the limits and `cycle_edges`, which only a live view reads when
  queried (so the file snapshot with its content ids, the settings' patterns, `lang` and
  `languages`); the content of each SCIP index and jscpd report and of the two
  extensions of this workspace; the loaded sitting_duck version; and the settings'
  layers. A variable only a query reads is not in it: the saved views read variables when
  they are queried.
- **Build**, when `<cache_dir>/load-<md5 of the key>.duckdb` does not exist: under the
  lock file `load.lock`, the prelude, the view files, `refresh.sql`, the layer check and
  the display language's schema run into a database at a temporary path; then
  `refresh.sql`'s cache file and syntax-tree file are copied beside it
  (`load-<key>.cache.duckdb`, `load-<key>.ast.duckdb`) and it is renamed into place.
- **Attach**: the command's in-memory database runs the prelude and `00_load.sql` (their
  variables and macros belong to the connection, and the key is read from them), attaches
  the saved database as `saved` and the two copies as `cache` and `ast_cache`, all
  `READ_ONLY`, and puts `saved.main` and the saved database's other schemas (`rust`)
  after `memory.main` on the search path. The saved views bind inside their own database;
  what a command creates goes to the in-memory one.
- **Several commands at once**: a DuckDB file opened for writing locks out every other
  process, readers included, so readers open only the copies and the saved database, and a
  build writes only the shared cache files and its temporary file. Measured on this
  repository: two readers and two commands needing a new state at once all return, the
  readers in about 5 s while the build runs (about 25 s), the two builds one after the
  other; four commands over an existing saved loading at once take 3–4.5 s each.
- **Measured**: a command over a saved loading takes 2.6 s for `SELECT 1` and 3.1 s for
  `size` (12.5 s and about 15 s before); a build adds 20–30 s to the command that runs it.
  Every query's output equals the earlier loading's, but for the order of rows that tie
  on every `ORDER BY` key, which varies from run to run in both (`size`).

## Check

```sh
uv run --locked --script duckdb-ext/sql/check.py fixture          # assertions on a generated fixture
uv run --locked --script duckdb-ext/sql/check.py fixture --print  # the same rows, printed
uv run --locked --script duckdb-ext/sql/check.py repo REPO        # counts and every query's first rows
uv run --locked --script duckdb-ext/sql/check.py refresh REPO     # each cached layer against its definition
uv run --locked --script duckdb-ext/sql/check.py measure REPO --runs 3  # each query live, building and with the cache
```

`fixture` builds a git repository in a temporary directory: a Cargo workspace of two
crates (`shapes`, a library with a trait, a constant, a struct, a trait impl with an
associated type, two inherent impls one of them `#[cfg(test)]`, a `#[cfg(test)]` module,
a TODO, an unused function and two sibling modules calling each other through a `From`
impl; `app`, a binary using it, an integration test and a file the settings name a test),
a second workspace nested in it (`tools/`, with an enum of a unit variant and a struct
variant matched in a function), a file outside every workspace and a file the
settings exclude. It indexes both workspaces with rust-analyzer (`RUST_ANALYZER`; skipped
with a message when missing), writes two jscpd-shaped reports (a pair between two types a
conversion joins, found by both reports with the sides swapped and merged; one that is
not; a copy inside one unit, kept; a run matching itself one line lower, dropped), fills
the settings' tables as `code-db` does (`exclude_patterns`, `extra_test_paths`,
`extra_test_attributes`, two layers), reads `refresh.sql` and checks every cached
layer against its view's definition (below), and asserts over the cache every row of
`files` and `units`, `unit_owner_types`, `type_interfaces`, `member_implementations`,
`type_conversions`, `type_parts`, `field_accesses`, `unit_edges`, `namespaces`, `package_edges`,
`namespace_cycles`, `unit_quality`, and every query with its parameters (`size` at three
levels, `coupling` with `min_packages` and at the file and package levels, `unreferenced`
with the structural rows, `duplication` with tests and per report), `clone_report_pairs`
and `clone_pairs`, the layers emptied (no violation) and doubled (an error), and
`unit_dependencies` without its unit (an error). It then asserts a second read keeping
the file, the refusal to read it twice, and an edit building another file (checked the
same way); and that the views exist and are empty
without indexes and reports. Last, a second repository, one crate `flow` of known
control-flow shapes (a nested `if` in a loop with an `else if`, a `match` with guards, a
nested `match` and `&&`/`||`, `?` chains, closures with branches, a fn inside a fn with
a bare `loop` and a let-else in the outer one, macro invocations holding `if`, a `while
let` with a let chain, an inline module, an enum whose variants are referenced in an
or-pattern, a guard and `vec![...]`), asserts `unit_complexity`, the trees' tops,
sizes and own nodes, the macro arguments as tokens, the `complexity` query, and each
variant reference's `occurrence_ast` row, through
`refresh.sql` with its layers checked. The syntax trees' cache is checked in the first repository: the
first read parses every file, the kept read none, and after the edit only the edited
file is parsed (its node count inserted, its old content id dropped), with every cached
view, query and `unit_quality` equal to a cold build in another cache directory.

**Each layer against its definition.** Before `refresh.sql`, `check.py` records the
SELECT the view files define each replaced view by (`duckdb_views()`); after it, it
computes each one as it then stands, so that the views it reads are the cached layers
before it, and compares it with that layer's copy. Each layer's definition is checked on
its own, and by induction the cache equals the views read live. Reading every view live
instead expands every view below it again at each reference (`unit_quality`'s plan read
the SCIP indexes 141 times on the fixture): the fixture took 8 minutes that way, 46
seconds this way (2026-11-02, `docs/research/code-db-live-checks-2026-11-02.md`). A
cache built wrongly is caught at its layer (`unit_edges` copied with `LIMIT 1`: 32 rows
missing).

Every connection takes its limits from `code-db limits REPO --json` (the binary
`duckdb-ext/code-db/target/release/code-db` that `duckdb-ext/build.sh` builds, or
`CODE_DB`), with `--set`'s `memory_limit`, `threads` and `temp_limit` passed to it.
`check.py` reads the SQL files in-process and does not read a `.code-db.toml`; the
fixture sets the variables and tables itself.

`code-db`'s own tests are in `../code-db/` (`cargo test`): the settings file, the limits
from a fake `/proc/meminfo` and DuckDB's size formatting, the markdown renderer and the
statement splitter, workspace and Go module discovery and index names, an end-to-end
run on a Go fixture (two modules indexed with scip-go and no rust-analyzer needed, the
`.go` files handed to jscpd, every unit's row, a struct's field as its part, the unit edges
across files and packages; skipped without `scip-go`), and an end-to-end run on a Rust
fixture repository: `index` with a stand-in jscpd (both workspaces indexed, the files in
scope handed to jscpd), the `layer_violations` row and the cycle's `violating_edges`, the
settings' test rules and exclusion, a duplication pair, and a query without the reports
(runs) against one that needs them (stops). `duckdb-ext/check.sh` runs them.

## Layout

| File | Defines |
| --- | --- |
| `00_load.sql` | `INSTALL`/`LOAD` of sitting_duck, `LOAD` of the two extensions; the limits it is given (Limits); parameter defaults; the settings' tables `config_layers`, `config_layer_deps` (created empty when missing); the macros `path_glob_regex`, `path_glob`; `is_source_file`, `tracked_source_files(path, mode, blob_id)`; the snapshot `source_files`/`source_paths`; the lists `scip_indexes` and `clone_reports`, `clone_report_bytes`; the limits line as its last result |
| `views/files.sql` | `files(file_id, path, language, mode, blob_id)`, `sources(file_id, content)`, `source_lines(file_id, line, text, is_blank, is_comment, nonblank_through)`, `file_ast` (Files) |
| `views/scip.sql` | `scip_index_occurrences`, `scip_index_symbols`, `scip_index_relationships`, `scip_index_metadata`, `scip_index_roots`; `scip_document_occurrences`, `scip_document_symbols`; `scip_occurrences`, `scip_symbols`, `scip_relationships` (SCIP) |
| `lang/rust.sql` | `rust_terms`, `rust_value_terms`, `rust_file_namespaces`, `rust_visibility_boundary`, `rust_namespace_references`, `rust_control_nodes`, the macros `impl_base_name`, `impl_generic_arg`; `rust_unit_rows`, `rust_units` (Units), `rust_type_facts`, `rust_type_parts` (Types), `rust_field_access_contexts` (Graph) |
| `lang/go.sql` | `go_terms`, `go_value_terms`, `go_file_namespaces`, `go_visibility_boundary`, `go_namespace_references`, `go_file_ast`, `go_control_nodes`, `go_units` (Units), `go_type_facts`, `go_type_parts` (Types), `go_field_access_contexts` (Graph) |
| `views/terms.sql` | `lang_terms`, `lang_value_terms`, `lang_visibility_boundaries`, the macros `visibility_boundary`, `display_language`, `term_swap`, `display_term`, `internal_term`, `display_column`, `display_select`; `display_ddl` (Names) |
| `views/units.sql` | `derived_units`, `units`, `unit_ast` (Units) |
| `views/graph.sql` | `unit_occurrences`, `occurrence_ast`, `symbol_units`, `unit_references`, `unit_edges`, `unit_contains`, `unit_ancestors`, `type_facts`, `type_fact_units`, `unit_owner_types`, `type_interfaces`, `member_implementations`, `type_conversions`, `type_parts`, `field_access_contexts`, `field_accesses`, `file_namespaces`, `namespaces`, `unit_namespace`, `namespace_edges`, `package_edges`, `namespace_cycle_edges`, `namespace_cycles`, `namespace_layer_matches`, `namespace_layers`, the macro `graph_layer_violation`, `namespace_layer_violations`, `package_cycles` (Graph) |
| `views/clones.sql` | `clone_report_pairs`, `clone_pairs`, `clone_sides` |
| `views/quality.sql` | `unit_scope`, `namespace_references`, `unit_fan_in`, `unit_fan_out`, `unit_reference_status`, `unit_debt_markers`, `unit_clones`, `unit_own_ast`, `control_nodes`, `unit_constructs`, `unit_complexity`, `unit_quality` (Axes) |
| `queries/*.sql` | one statement each: `size`, `duplication`, `coupling`, `interface`, `public_surface`, `intent`, `unreferenced`, `namespace_graph`, `namespace_cycles`, `layer_violations`, `unit_dependencies`, `complexity`; the header states the question, the axis, the evidence, the settings it reads and the parameters |
| `refresh.sql` | the cache, the syntax trees' included (Cache) |
| `jscpd.sh` | the two jscpd reports `views/clones.sql` reads |
| `empty-jscpd-report.json` | a report with no duplicates, always in `clone_report_pairs`' list |
| `../code-db/` | the launcher, `code-db` (Running) |
| `check.py` | the check above |

## Conventions

- **Lines are 1-based and inclusive** everywhere (`start_line`, `end_line`), as in
  jscpd; columns are 1-based, the end the column after the last character.
- **Paths are repository-relative** with `/`. `files.file_id` is the position in the
  sorted file list; `units.unit_id` the position in the unit order (Units).
- **Neutral vocabulary**: unit kinds `function`, `method`, `type`, `namespace`, `macro`,
  `constant`, `file`; the SCIP kind is kept as `symbol_kind`; type parts `field`,
  `variant`. Language knowledge about units (the
  kind mapping, the test rules, ranges the indexer does not give)
  lives in one file per language under `lang/`, a view `<language>_units` that
  `views/units.sql` takes into `derived_units`, its files' namespaces in
  `<language>_file_namespaces` (`file_namespaces`), its two names (Names) in
  `<language>_terms` and its names for vocabulary values in `<language>_value_terms`,
  its visibility boundary in `<language>_visibility_boundary`, the references that name
  its namespace units in `<language>_namespace_references`, its control constructs
  in `<language>_control_nodes`, and what it says about types (members, implementations,
  conversions) in `<language>_type_facts`, a type's fields and variants in
  `<language>_type_parts`, the syntax that writes or constructs a field in
  `<language>_field_access_contexts`; another language adds its file there, its ten
  views to the unions in `derived_units`, `file_namespaces`, `lang_terms`,
  `lang_value_terms`, `lang_visibility_boundaries`, `namespace_references`,
  `control_nodes`, `type_facts`, `type_parts` and `field_access_contexts`, its extension
  to `languages` and its indexer to `code-db index`. A unit's `entry` (what runs it
  without a reference) is a column of `<language>_units`. No view outside `lang/` holds
  a language's rules.
- **A view reads each source once.** A view or common table expression that is not
  `MATERIALIZED` is expanded at every reference; the views materialize what they read
  more than once, and the cache materializes the layers.

## Parameters

DuckDB variables (`SET VARIABLE name = value`). A view or query reads them when it runs,
so a change applies to the next query, except the file list and the two input lists,
which `00_load.sql` takes as snapshots.

| Variable | Default | Read by |
| --- | --- | --- |
| `repo` | required; an absolute path | everything |
| `memory_limit`, `threads`, `temp_limit`, `temp_directory` | unset (DuckDB's defaults); `code-db` sets them to the derived limits (Limits) | `00_load.sql` |
| `limits` | unset; `code-db` sets it to its limits line | `00_load.sql` (its last result) |
| `include_untracked` | `false` (also list untracked files that are not ignored) | `00_load.sql`, `refresh.sql` |
| `exclude_patterns` | `[]` (path patterns on the relative path, `path_glob`) | `00_load.sql`, `refresh.sql` |
| `languages` | `MAP {'rs': 'rust', 'go': 'go'}` (extension to language) | `00_load.sql`, `files`, `go_file_ast` |
| `lang` | NULL (every language of `languages`; a language's name: only its extensions, and it is the display language) | `00_load.sql`, `display_language` |
| `scip_indexes` | the `*.scip` files of `repo/target/code-db/scip/` | `views/scip.sql`, `refresh.sql` |
| `clone_reports` | the reports `repo/target/code-db/jscpd/{exact,normalized}/jscpd-report.json` that exist | `clone_report_pairs` |
| `extra_test_paths`, `extra_test_attributes` | `[]`; `code-db` sets them from the settings file | `derived_units`, `refresh.sql` (key) |
| `cache_dir` | `repo/target/code-db/cache` | `refresh.sql` |
| `cycle_edges` | `'collapsed'` (`'raw'`: every namespace edge) | `namespace_cycle_edges` and what reads it |
| `level`, `kind`, `include_tests` | `'unit'`, NULL, `false` | `size`, `coupling` (`kind` and `include_tests` also other queries) |
| `source` | NULL (both reports; a report's name: the pairs it found) | `duplication` |
| `min_packages`, `min_namespaces` | 3 (the one of the visibility boundary) | `coupling` (`contract_candidate`) |
| `min_parameters` | 0 | `interface` |
| `include_structural` | `false` | `unreferenced` |
| `package` | NULL (all packages) | `namespace_graph`, `namespace_cycles` |
| `path`, `unit_kind`, `qualified_name`, `depth`, `direction` | required, required, required, 1, `'both'` (`'in'`, `'out'`) | `unit_dependencies` |

How parameters reach the table functions: `getvariable('…')` is accepted as an argument
of `read_text`, `read_json`, `read_blob`, `glob`, `ATTACH` and the git and scip
functions inside a view, and is evaluated when the view is scanned. `LOAD` takes only a
literal, so the extension paths are fixed in `00_load.sql`. `read_json` and `read_blob`
need at least one file, which is why `empty-jscpd-report.json` is always in their lists.

## Deliberately not here

- **History**: blobs, unit changes, lineage, churn, co-change and the before/after
  comparison were removed with the decision of 2026-10-29; the comparison is to come back
  as a diff of obstacle lists over two SCIP indexes.
- The exhaustive-`match` check (above).
- TypeScript (its SCIP indexer and the unit mapping). Neither language's
  implementations are unit edges (a call through an interface reaches the interface's
  member, not its implementations).
