# DuckDB extensions

These crates link DuckDB 2.0 dynamically, from the machine-level install
`scripts/install-duckdb-prefix.sh` leaves in `~/opt/duckdb/current`.

- The rpath in `~/.cargo/config.toml` (the script's header) is
  load-bearing: libduckdb-sys links by name only, so without it the loader
  resolves the system's `libduckdb.so` (1.5.0 on Void) and the binary runs
  another engine than the bindings target. Check with `ldd`: a binary that
  links DuckDB must show the `~/opt/duckdb/current` path. A test asserting
  the engine version proves nothing, because `cargo test` puts build-script
  link dirs on the loader path.
- Keep `duckdb` declared `default-features = false`. From 1.20000.0 its
  defaults add libduckdb-sys's `download-lib`, which resolves before
  pkg-config, fetches a prebuilt library during the build, and emits no
  rpath.
- Shared, not static: DuckDB 2.0 ships `core_functions` (`now()`,
  `range()`, ...) as a separate static archive the static link does not
  pull in, so a `DUCKDB_STATIC=1` build fails at query time with `Scalar
  Function with name "now" is not in the catalog`.
- The crate's version encodes the engine its bindings target (1.20001.0 =
  DuckDB 2.0.1); the system package is not that engine.
