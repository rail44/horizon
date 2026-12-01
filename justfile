# Build everything (the daemons, the agent and the extensions included) and launch the freshly built binary
# directly. Bypassing `cargo run` keeps cargo's environment (CARGO_*,
# RUSTUP_*, LD_LIBRARY_PATH into target/debug) out of Horizon and the daemons —
# see docs/tasks/backlog.md item 12.
dev *ARGS:
    cargo build --workspace
    ./scripts/agent.sh build
    ./scripts/extensions.sh build
    ./target/debug/horizon {{ARGS}}

# Same as `dev`, but release-optimized — halves redraw-processing cost
# versus a debug build (see the terminal keystroke latency investigation),
# at the cost of a slower build.
dev-release *ARGS:
    cargo build --workspace --release
    ./scripts/agent.sh build --release
    ./scripts/extensions.sh build --release
    ./target/release/horizon {{ARGS}}

# Build everything and launch Horizon from a minimal ad-hoc-signed .app
# bundle — the only launch shape macOS's UNUserNotificationCenter delivers
# desktop notifications for (a bare ./target/debug/horizon is silently
# ignored; NSUserNotification, which needed no bundle, stopped routing on
# macOS 26). See scripts/dev-bundle.sh.
dev-bundle *ARGS:
    cargo build --workspace
    ./scripts/agent.sh build
    ./scripts/extensions.sh build
    ./scripts/dev-bundle.sh {{ARGS}}
