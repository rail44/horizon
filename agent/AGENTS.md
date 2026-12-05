# horizon-agent

This is a workspace of its own: build, lint and test it with
`./scripts/agent.sh` (`build`, `clippy`, `nextest run`), which builds into
the root's `target/`.

What the agent does with a build, with the real provider, is seen without
the running Horizon and without restarting it: after `cargo build
--workspace` and `./scripts/agent.sh build`,

```sh
./target/debug/horizon-agent-probe --dir <directory> "<prompt>" ["<prompt>"...]
```

starts the `horizon-agent` beside it as its child, with a data home of its
own, runs one session there and prints every message, tool call and
approval as a JSON line. Approvals are denied unless `--approve`; it reads
the user's `config.toml`; `crates/horizon-agent-probe/src/main.rs` says
the rest.
