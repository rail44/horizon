# terminald 分離 — ターミナルを reload の巻き添えから外す

Status: implemented 2026-07-30。当時の wire は v17（番号は以降 drift するため、現行値はコード — `TERMINAL_PROTOCOL_VERSION` — を参照）。

## 動機

ターミナルの PTY を持つプロセスを、ほかの理由(エージェントのコードの変更、設定の
反映)で再起動しないで済むようにする。中で走る対話 CLI が道連れになるのを避ける。

## 先行事例の要点（2026-07-30 の調査）

- tmux/screen は「旧 server が旧バイナリで走り続け、新 client が
  attach する」を ~12 年成立させている。条件はプロトコルの実質凍結
  （追記のみ・引退 slot は墓標化・bump しない規律）
- server の hot-swap / fd 引き継ぎは tmux/screen/zellij/mosh の
  どこにも存在しない（その後 Horizon は実装した:
  `docs/terminald-handover-design.md`）
- tmux 3.6 事件: 12 年守った番号の下（vendored imsg の fd-passing）
  が変わり沈黙破壊。**凍結は自分が所有する層しか守らない** — 下層
  変化には clean refuse で備えるのが唯一の防御
- zellij の教訓: 完全一致要求は「黙って消える」を生む。tolerant +
  疎 epoch へ転向した（Horizon の範囲交渉は最初からその形）

## 決定

1. **`horizon-terminald` を分離する**: TerminalHost と全 PTY を所有し、
   自分の socket を持つ（on-demand spawn）。
2. （なくなった: エージェントはデーモンではなく、シェルの子プロセスになった。）
3. **`Reload Terminal Runtime` は別の明示的なコマンド**。今はターミナルを
   次のビルドへ引き継ぐ（`docs/terminald-handover-design.md`）。
4. （なくなった: 2 と同じ。）
5. **terminal 向き wire 型は append-only**。reshape は terminald 再起動を
   要求する重い変更として扱う。
6. **binary 不一致は clean refuse + 再起動案内**（hello の `binary_id` を
   使い、silent 継続にしない）。
7. **backstop はスナップショット復元**（workspace restore）。

## Geometry at runtime entry points (2026-09-24)

Wire geometry remains a plain `TerminalSize`. Spawn and resize normalize its
cell dimensions with the emulation engine's minima (two columns, one row)
before updating both the PTY and core. The core also normalizes direct
session-loop input. Zero dimensions previously panicked during construction
or resize; a one-column screen cannot hold a wide cell safely. Valid sizes
and supplied pixel dimensions remain unchanged, including zero pixels for
unknown geometry. This adds no protocol fields or user configuration.

## Working directory publication (board #69)

`horizon-terminald` publishes each terminal session's current working
directory to the shell as `TerminalUpdate::WorkingDirectory(PathBuf)` on the
attachment's events channel. The variant was appended to `TerminalUpdate`
(additive; `TERMINAL_PROTOCOL_VERSION` unchanged).

- **What.** The cwd of the session's PTY child process (the shell), read with
  `sysinfo` from the pid kept on `HostedTerminal`; a program the shell runs
  changing its own cwd does not move it.
- **When.** Once right after spawn (a failed read falls back to the cwd the
  child was spawned with), then whenever the PTY's output has been
  quiet for 200 ms (`CWD_SETTLE`): a `cd` redraws the prompt, so
  the read follows that redraw. With no output since the last read nothing
  is armed, so an idle terminal is never sampled.
- **Dedup and resync.** The last published value is kept per session; a read
  equal to it sends nothing. Every newly installed subscriber (create or
  attach) is sent the kept value first, so a restarted shell learns each
  reattached terminal's cwd without persisting it.
- **Spawn inheritance unchanged.** `resolve_cwd` still reads the *source*
  terminal's cwd at the moment a new terminal is spawned from it; it does not
  use the published value.

The shell records the value in the workspace model's per-session
`directory` (`src/workspace/mod.rs`),
the slot agent sessions fill with their resolved root, so agent spawns from a
terminal, "Open Terminal in Session Directory", and the session manager read
both kinds the same way.

## Reconnection after an established disconnect (2026-12-21)

A connection that ends after establishment is made again by the client
runtime, with the same capped backoff the pre-hello retries use. The mux
task's own error (`ChMuxError`: end of stream, timeout, protocol error) is
reported on stderr and fanned out to the panes as a
`TerminalUpdate::Error`, and the daemon logs why its mux task ended.

Every route that held a live attachment is attached again on the new
connection. The pane kept its view, so the runtime asks the daemon for the
terminal's state (`TerminalCommand::WantState`) once the new attachment is
wired; a session the daemon answers `TerminalNotFound` for reports
`TerminalUpdate::Exited`, which the workspace reads as an ended session.
The pane's command path survives the drop through a tap
(`CommandTap`, `crates/horizon-shell-runtime/src/routing.rs`): the pane's
forwarding thread hands each command to whichever attachment currently
holds the receiving half.

The deliberate teardowns are not reconnected: `drain`, and a `hand_over`
that replaced the image, end the connection on purpose, and the shell
replaces the runtime with a fresh one (`Reload Terminal Runtime`).
