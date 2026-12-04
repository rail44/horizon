# ACP の resume・接続の終わり・エージェントの寿命の調査(2026-12-05)

Horizon の再起動をまたいでエージェントのプロセスを生かしておく案(board #121、ブランチ
`process-daemon` に残した設計 `docs/process-daemon-design.md`)を検討したときの調査記録。
その案は、この調査を受けて取りやめた(board #121、2026-12-05)。ここでは判断はせず、
調べた事実だけを残す。

## 確かめ方と確かさ

- **仕様**: ACP v2 のサイト(agentclientprotocol.com/protocol/v2 の prompt-lifecycle、
  session-setup、cancellation、transports、overview、tool-calls、elicitation)と、
  RFD(rfds/v2/session-resume-replay、rfds/session-cursors)を、2026-12-05 に調査役のエージェントが
  読んだ。型の定義は `agent-client-protocol-schema` 1.22.0(このリポジトリが使う版)を私が読んだ。
  仕様の原文(`agentclientprotocol/agent-client-protocol` @69b215b6)のうち transports の
  Shutdown の段落は私も確かめた。
- **実装の調査**(3 と 4): 調査役が各リポジトリを 2026-12-05 に浅く取得してソースを読んだ。
  動かしてはいない。各行の確認者を併記する。「推測」とあるものはコードで確かめていない。

## 1. 仕様が決めていること

### ユーザーの入力はエージェントが書き返す

- 「The Agent **MUST** also report the inserted user message through a `user_message` update
  with the full `content` array or streamed `user_message_chunk` updates.」(prompt-lifecycle)
- 「A Client **MAY** keep showing the prompt as it sent it」(同)

### 接続とセッション

- 「On a connection, a session is **active** from a successful `session/new` or
  `session/resume`」「When the connection ends, its sessions stop being active.」
  「The Agent **MAY** continue or cancel their foreground work」(session-setup)
- 「Whether a session can be active on more than one connection at once is up to the Agent.」(同)
- 「Resuming a session that is already active on the connection synchronizes it again」(同)
- 「A Client attaching to a session can rebuild its transcript from a full replay.」(同)
- 「Clients detect a lost connection or an exited Agent process themselves. No update can report
  them.」(prompt-lifecycle)

### `session/resume` と `replayFrom`

- `replayFrom` を省くと履歴を送らない(「the Agent **MUST NOT** replay the conversation
  history」)。`{"type": "start"}` で、残している履歴を全部送る(「the Agent **MUST** replay all
  retained conversation history」)。`start` 以外の指定は RFD の段階。
- 届く順: 履歴の `session/update` → `replay_complete` → 今の状態の `state_update` →
  resume の答え → 続きの更新。
- 「For every successful resume, the Agent **MUST** send a current `state_update`」
  「`session/resume` does not imply idle」「Work that is still running after resuming keeps its
  live status and continues with live updates.」(session-setup)
- 「It contains the history the Agent retained, not necessarily everything the Client saw live.」
  (同。再生される履歴は、クライアントが見たものと一致する保証がない)

### 承認の要求(`session/request_permission`)

- 再生には含まれない: 「Replay does not include: … Pending permission requests and
  elicitations.」(session-setup)
- 接続が切れた場合だけ決まりがある: 「If connection loss made a pending permission request or
  elicitation unusable, the Agent **SHOULD** reestablish it or safely resolve the wait.」
  (session-setup)、「The Agent can then reestablish the request once the Client resumes the
  session.」(tool-calls)
- 承認待ちの途中の resume: Waiting for user action の節の表の行
  「Resume during blocked work | Current `requires_action` snapshot → resume response」。
  `requires_action` はターン全体が操作待ちという 1 つの印で、どの要求を待っているかは含まない。
  「Clients present those requests independently of the aggregate state.」
- 同じ接続のまま resume したときに要求を出し直すかは、決めていない。session-resume-replay の
  RFD は「A requirement to resend work in progress is left until Agents on remote transports
  need it.」と先送りしている。
- 取り消し: 「On `session/cancel`, the Agent stops waiting for pending permission requests of the
  cancelled foreground work」「**MUST** cancel each of them with `$/cancel_request`.」
  「A Client that receives it for a pending permission request **SHOULD** dismiss the prompt」
  (cancellation)
- `session/close`: 「Before responding to `session/close`, the Agent **MUST** cancel every pending
  permission request」(session-setup)
- ツール呼び出しに「承認待ち」専用の状態はなく、`pending`(まだ始まっていない)に含まれる
  (tool-calls)。

### 要求の id

- 「request IDs **MUST** be a string or an integer, never `null`.」
  「A sender **MUST NOT** reuse an ID while a request with that ID is still awaiting a
  response.」(overview)

### 標準入出力での接続の終わり

- 「To end the connection, the Client closes the Agent's `stdin`. The Agent treats end of input as
  the end of the connection: its sessions stop being active, and it **SHOULD** exit once it has
  finished or stopped its work. If the Agent does not exit within a reasonable time, the Client
  **MAY** terminate the process, for example with `SIGTERM` and then `SIGKILL`.」(transports、
  原文で確認)
- 標準入出力では、接続の終わりは標準入力の終わり(EOF)だけで表される。いったん終わった標準
  入力は開き直せないので、同じプロセスに次の接続を張ることはできない。
- クライアントがエージェントに「接続が終わったときと同じ振る舞い」をさせる要求はない。v2 の
  クライアント→エージェントの要求(`AgentMethodNames`)は `initialize`、`auth/*`、
  `providers/*`、`session/new`・`resume`・`close`・`list`・`delete`・`fork`・`archive`・
  `unarchive`・`status`・`options`・`set_title`・`set_config_option`・`prompt`・`cancel`、
  `tool_call/cancel`、`terminal/cancel`、`mcp/message`。

### エージェント→クライアントの要求

`ClientMethodNames`: 要求は `session/request_permission`、`elicitation/create`、
`mcp/message`。通知は `session/update`、`elicitation/complete`、`auth/status_update`。
ほかにプロトコル全体の `$/cancel_request`。

## 2. Horizon 自身の振る舞い(このリポジトリのコード、私が確認)

- `horizon-agent` は標準入力が終わると、ターンを止め、人の答えを待っていた呼び出しを記録に
  残す。次の `session/resume` で出し直す(`agent/src/acp/mod.rs` の `ending` と `resume`)。
  ただし、そのセッションのターンが動いている最中は出し直さない。
- `horizon-agent` は、取り消しで承認待ちをやめるときに `$/cancel_request` を送らない
  (`agent/src/acp/turns.rs` の `tokio::select!` で `cancel.cancelled() => return None`)。
  仕様の MUST に合っていない。
- エージェントの拡張(`plugins/agent`)は `$/cancel_request` を扱わない。エージェントが
  承認を取り下げても欄が残る。
- テスト用の台本のエージェント(`crates/horizon-scripted-agent`)は `replay_complete` を
  送らない。
- `horizon-terminald` は接続を一度に 1 つしか受けない(`horizon-wire` の `daemon::run`)。

## 3. エージェント実装: resume のときに答えていない承認をどう扱うか

| 実装(コミット) | ACP | resume / load | 答えていない承認の出し直し |
|---|---|---|---|
| claude-agent-acp v2(`agentclientprotocol/claude-agent-acp` @871487e) | v2 | resume | しない。`requires_action` を送るだけで、元の要求は同じ接続で待ち続ける(`src/v2/agent.ts` の `resumeHeld`、`src/v2/session.ts` の `resumeSnapshot`。私も確認) |
| codex-acp(@296069e) | v1 | load / resume | しない |
| gemini-cli(@d2d10b9) | v1 | load | しない |
| Goose(`aaif-goose/goose` @fa09753) | v1 | load | ターンが動いていないとき(プロセスを起動し直したあと)だけ、記録から出し直す(`load_session.rs` の `already_running`。私も確認) |
| OpenCode(@d9c34f2) | v1 | load / resume | しない |
| ACP 公式 TypeScript の例(@89a878b) | v2 | resume | しない。`state_update` だけ |
| Qwen Code(@9d75818) | v1 | load / resume | しない |

接続が終わったとき: claude-agent-acp は開いている要求を `$/cancel_request` で取り下げて
終了する。公式 TypeScript の SDK は答えのない送信済みの要求を失敗にする。Qwen Code は
エラーを拒否として扱う。Goose は接続が切れてもセッションを動かし続ける(推測を含む)。

## 4. ACP クライアント: アプリの終了時にエージェントのプロセスをどう扱うか

| クライアント(コミット) | 終了時・ビューを閉じたとき | 起動し直したとき |
|---|---|---|
| Zed(@b0724201) | プロセスグループごと即座に SIGKILL(v2。`OwnedChild` の Drop、`on_app_quit`) | 新しいプロセスと `session/resume` / `load` |
| codecompanion.nvim(@4280952b) | 終了時に `session/close`、そのあと SIGTERM | 新しいプロセスと `session/load` |
| avante.nvim(@c20875d8) | 終了時に止め、残れば強制終了。エディタ終了後に残るのは不具合として直した(issue #2749) | 新しいプロセスと `session/load` |
| acp.el / agent-shell(@041470ec / @d9f31886) | バッファを閉じるとグループに SIGTERM、5 秒後に SIGKILL | 新しいプロセスと `session/resume` / `load` |
| Toad、Obsidian のプラグイン、VS Code の拡張 | 終了時に SIGTERM(SIGKILL まで行うものもある) | プロセスの引き継ぎなし |
| 公式 SDK(Rust・Python・TypeScript) | 標準入力を閉じ、待って SIGTERM、SIGKILL | ― |
| acpx(`openclaw/acpx` @170985b6) | エージェントを切り離した別プロセス(queue owner)が持ち、起動したコマンドより長く生きる。待機 300 秒で終わる(`--ttl 0` で終わらない)。`spawn(…, { detached: true })` は私も確認 | 後の呼び出しはソケットでその別プロセスにつなぐ。エージェントが死んでいれば `session/resume` / `load` |
| JetBrains(ソース非公開) | 文書は「サブプロセスとして起動する」とだけ | 記述なし |

エディタや IDE はどれも、アプリやビューの終わりとともにエージェントを終わらせ、再起動後は
新しいプロセスとセッションの resume / load で戻す。プロセスを生かしておく例は acpx だけ。
