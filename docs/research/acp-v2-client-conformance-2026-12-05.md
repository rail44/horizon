# ACP v2 のクライアントとしての準拠の洗い出し(2026-12-05)

ACP v2 がクライアントに求めることと、Horizon の ACP クライアント(エージェントの拡張
`plugins/agent`、更新を畳む `crates/horizon-session-model`)が実装していることの対照。
判断(どれから直すか)は board に置く。

## 確かめ方と確かさ

- 対象のコード: main 72718898(+ 文書のコミット 44e9b6c6)。型は `agent-client-protocol-schema`
  1.22.0(拡張で有効な feature は `unstable_protocol_v2`、`unstable_session_fork`、
  `unstable_session_cursors`、`unstable_session_options`)。
- 仕様: https://agentclientprotocol.com/protocol/v2/*.md(2026-12-05 取得)。
- 調査役のエージェントがコードと仕様の文を突き合わせた。動かしてはいない。[検証] はコードを
  読んで確かめたもの、[推測] は振る舞いや影響を推し量ったもの。
- 調査役の指摘のうち、次の 5 か所は私も確かめた: `fold.rs` の `_ => {}`(chunk 4 種を捨てる)、
  `StateUpdate::Unknown` を無視、`adapter.rs` の「ターンが終われば Cancelled」、`client.rs` の
  `terminal/cancel` に `session.id`、`read_only_tools` の `mode=read-only`。

**読み直し(2026-12-05)**: 「不足」の欄は、はじめ、仕様がその話題に触れている文を前後を確かめずに
「求められていること」として数えていた。原文を文脈ごと読み直し、次の行を直した: 理解できない subject、
subject の説明と option の名前、子の `session_message`、`terminal_update`・`terminal_output_chunk`、
`session_message(_chunk)`、`session/prompt` の `idempotencyKey`。直した行には「読み直し」と書いた。

パスの略: `client.rs` = `plugins/agent/src/client.rs`、`rpc.rs` = `plugins/agent/src/rpc.rs`、
`fold.rs` = `crates/horizon-session-model/src/agent_model/fold.rs`、`adapter.rs` =
`crates/horizon-session-model/src/agent_view/adapter.rs`。行番号は 72718898 のもの。

## 1. クライアントへの MUST / SHOULD

| 仕様の要求(ページ) | 強さ | Horizon の現状 | 不足 |
|---|---|---|---|
| "Clients **MUST** key entities by both type and ID"(prompt-lifecycle) | MUST | [検証] user と agent のメッセージを role を見ずに `messageId` だけで探す(`fold.rs:233-263`)。`patch_message` は role も上書き(`:218`) | 一部 |
| "An update or chunk for an ID the Client hasn't seen creates the entity… Clients **MUST NOT** drop it"(prompt-lifecycle) | MUST | [検証] message と thought の chunk は要素を作る。`tool_call_content_chunk`・`terminal_output_chunk`・`compaction_summary_chunk`・`session_message_chunk` は `_ => {}`(`fold.rs:191`)で捨てる | 一部 |
| "Clients **MUST** accept both plan types and `plan_removed`… Accepting a plan does not require displaying it"(agent-plan) | MUST | [検証] どちらも無視(`fold.rs:191`) | 規則は満たす。表示なし |
| 未知の state は "**MUST NOT** treat it as `idle` or present the previous state as confirmed"。`unknown` では "Clients **MUST** stop presenting a prior `running`…"(prompt-lifecycle) | MUST | [検証] `Unknown` と `Other` は `_ => {}`(`fold.rs:360`)。前の phase が残る | 未実装 |
| "Clients **MUST** recognize `idle` as the end of foreground work even when the stop reason is omitted"(prompt-lifecycle) | MUST | [検証] 理由がなくても Idle(`fold.rs:333-336`)。`max_tokens`・`refusal`・未知の理由はすべて Failed(`:505-512`) | 一部 |
| "Clients **MUST** apply them idempotently… resume idle snapshots may carry the last stop reason… without creating a new completion"(prompt-lifecycle) | MUST | [検証] 直前が idle のときだけ繰り返しとみなす(`fold.rs:337-346`)。[推測] resume 直後の idle snapshot で `TurnEnded` が 1 つ増える | 一部 |
| "Clients **MUST NOT** reset the state to idle on the resume response"(session-setup) | MUST | [検証] 応答では状態に触れない(`client.rs:392-399`) | なし |
| "Clients **MUST NOT** rely on them to deduplicate replay"(session-setup) | MUST | [検証] resume のたびに作り直す(`client.rs:382`、`shown.rs:83`) | なし |
| `replay_complete` がなく応答が error なら "**MUST NOT** treat the updates as a complete replay"(session-setup) | MUST | [検証] `replay_complete` を読まない。error ならセッションを外す(`client.rs:401-404`) | 一部 |
| "Clients **SHOULD NOT** send a second `session/resume`… while the first one is pending"(session-setup) | SHOULD | [検証] 要求の前に `adopt` する(`client.rs:345, 385`) | なし |
| 未知の update は "**SHOULD** preserve its raw payload… and otherwise ignore it"(prompt-lifecycle) | SHOULD | [検証] `Other` を保ち、ログに残す(`client.rs:505-507`) | なし |
| "Receivers **MUST** ignore unrecognized properties"(extensibility) | MUST | [検証] 型付きの serde、`deny_unknown_fields` なし | なし |
| `$/cancel_request` は "**SHOULD** dismiss the prompt and answer with the `cancelled` outcome"(cancellation) | SHOULD | [検証] 通知を捨てる(`client.rs:232`) | 未実装(#123) |
| "The Client **MAY** answer a request it knows belongs to the cancelled work with `cancelled`"(prompt-lifecycle) | MAY | [検証] `cancel()` は保持中の承認を全部 cancelled で答える(`client.rs:663-666`)。子の要求も含む(`:220-225`) | 一部(background・子まで) |
| "The Client **SHOULD** preemptively mark all non-finished tool calls… as `cancelled`"(prompt-lifecycle) | SHOULD | [検証] 送ったときは印を付けない。ターンが終わった後に未完了を Cancelled と描く(`adapter.rs:516-518`) | 未実装 |
| "A Client **MUST NOT** treat anything as abandoned when `background` is not reported"(prompt-lifecycle) | MUST | [検証] 終わったターンの outcome のない呼び出しを、`background` を見ずに Cancelled と描く(`adapter.rs:516-518`) | 一部 |
| `background` の省略は "treats background work as unknown"(prompt-lifecycle) | 仕様の文 | [検証] 省略なら前のまま。追うのは terminal だけ(`fold.rs:291-310`) | 一部 |
| "Clients apply a `tool_call` subject's `toolCall` to their stored tool call exactly like a `tool_call_update`"(tool-calls) | 仕様の文 | [検証] 要求本体を使わない(`fold.rs:90-104`) | 未実装 |
| 理解できない subject は "use the common prompt fields or decline… with the `cancelled` outcome"(tool-calls) | SHOULD | [検証] `tool_call` 以外の subject(既知の `command` も)は表示せず cancelled で答える(`fold.rs:816-818`、`client.rs:532-534`) | なし(読み直し: 理解しない subject を cancelled で断るのは、この文が認める扱い) |
| "Clients **SHOULD** describe the operation from `subject`… show commands and paths in full"、option の `name` が範囲を言う(tool-calls) | SHOULD | [検証] allow_once(なければ allow_always)・reject_once(なければ reject_always)を自動で選ぶ(`client.rs:600-602`)。option の名前は出さない | なし(読み直し: 前者は Security の節の文で、操作を見せるときの描き方。後者「Clients **SHOULD NOT** infer the scope from `kind`」は「常に許可」の範囲を覚えるのはエージェントだという文脈で、今回だけ許可を自動で選ぶことはこれに反しない) |
| 認識できない status は "still in progress"、`paused` は paused、`"status": null` は pending(tool-calls) | 仕様の文 / SHOULD | [検証] `Paused` と `Other` は直前を保つ。null は無視(`fold.rs:426-434`) | 一部 |
| 表示できない画像・音声・resource は "**SHOULD** show a placeholder… **SHOULD NOT** drop it silently"(content) | SHOULD | [検証] テキスト以外の block を空文字にする(`fold.rs:515-520, 544-547`)。tool content の `Terminal`・`Session` を捨てる(`:566`) | 未実装 |
| 未知の diff operation は "show… generically"、未知の patch format は "as if `patch` were omitted"(tool-calls) | 仕様の文 | [検証] 未知の op を捨てる(`fold.rs:561`)。`patch.format` を見ない(`:564`) | 一部 |
| `session/close` への `-32002` を "**SHOULD** treat… as a successful close"(error) | SHOULD | [検証] エラーから残すのは `message` だけ(`rpc.rs:200-203`)。close の失敗は知らせになる(`client.rs:717-720`) | 一部 |
| 未実装のメソッドは `-32601`、不正な params は `-32602`(error) | MUST | [検証] 常に -32601(`rpc.rs:152-156`)。壊れた permission 要求も -32601(`client.rs:216`) | 一部 |
| stdio は改行区切りで、"The Client **MUST NOT** write anything… that is not a valid ACP message"(transports) | MUST | [検証] compact な JSON + `\n`。JSON でない行は飛ばす | なし |
| バッチは "receivers reject one with a single `-32600`… `id: null`"(transports) | 仕様の文 | [検証] 配列を黙って捨てる(`rpc.rs:211`) | 一部 |
| "**MUST** apply a session's `session/update` notifications in the order they are received"(transports) | MUST | [検証] 受けた順。未知のセッション宛ては 4096 件まで貯める(`client.rs:200-209`) | なし |
| 子: "Every Client **MUST**: understand `subagent_update`… understand `session_message` and `session_message_chunk`"(subagents) | MUST | [検証] `subagent_update` は扱う(`client.rs:191-194`、`fold.rs:723-766`)。`session_message` 系は無視(`fold.rs:191`) | 一部(読み直し: 「understand」は定義されていない。クライアントへの MUST は、ID が同じだけで 2 つの見え方を結びつけない、送った側から受け取った側を作らない・転送しない、の 2 つ。周りの文 "Clients can render "To …" … or "From …"" は表示する前提で書かれている。表示の要否は仕様からは決まらない) |
| 子への通知は "attribute… to that child"(subagents) | MUST | [検証] 子宛ての update は `early` に貯めるだけ。子の承認は親のペインに出す。[推測] 子はペインで開けない | 一部 |
| 接続が終わったら "**MUST NOT** keep presenting a child's last `running`… as confirmed"(subagents) | MUST | [検証] `Ended` は phase を Terminated にするだけ(`fold.rs:89`)。[推測] 子の行は running のまま | 一部 |
| 設定の一覧は setup 応答で置き換え、`set_config_option` の応答も "The response remains the source of truth"(session-config-options) | 仕様の文 | [検証] `session/new` の応答は使う(`client.rs:325-326`)。resume の `configOptions` と set の応答は捨てる(`:396-397, 707`) | 一部 |
| "**MUST** only send an advertised `configId`"(session-config-options) | MUST | [検証] `read_only_tools` のとき一覧を見ずに `mode=read-only` を送る(`client.rs:332-333`) | 未実装 |
| 未知の command type は "**MUST NOT** display it as a slash command"、setup 応答は空でも置き換える(slash-commands) | MUST | [検証] `command` 型だけ残す(`fold.rs:634-644`)。応答のリストが空なら適用しない(`client.rs:513-518`) | ほぼなし |

## 2. `SessionUpdate` の種類([検証] `fold.rs:119-193`)

| 種類 | Horizon の現状 | 不足 |
|---|---|---|
| `user_message(_chunk)`、`agent_message(_chunk)`、`agent_thought(_chunk)` | テキストだけ。user と agent の id を混ぜる | 一部 |
| `state_update` | running / requires_action / idle。`unknown`・`Other` を無視。background は terminal だけ | 一部 |
| `tool_call_update` | name、title、kind、locations、content(text と diff)、status、raw_input、raw_output。`capabilities`・テキスト以外・terminal / session の content は無視 | 一部 |
| `tool_call_content_chunk` | 捨てる | 未実装 |
| `terminal_update` | command、capabilities.cancel、exit_status。`output`・`cwd`・`size` は無視 | 一部(読み直し: 求められているのは端末を ID で覚えること。出力を表示することは求められていない。表示するなら安全に描くことが SHOULD) |
| `terminal_output_chunk` | 捨てる | 未実装(読み直し: 捨てずに端末を作ることは MUST。中身の表示は求められていない) |
| `plan_update` / `plan_removed` | 無視 | 表示なし |
| `available_commands_update` | 置き換える。`command` 型だけ | ほぼなし |
| `config_option_update` | model、thought_level、select、boolean | 一部 |
| `session_info_update` | title。cwd は `session/list` で読み直す | なし |
| `usage_update` | 無視 | 表示なし |
| `notice` | 表示する | なし |
| `compaction_update` | 扱う | なし |
| `compaction_summary_chunk` | 捨てる | 未実装 |
| `replay_complete` | 無視 | 未実装 |
| `subagent_update` | state、capabilities.cancel、title | なし |
| `session_message(_chunk)` | 無視 | 未実装(読み直し: 要否は 1 節の子の行のとおり) |
| 未知(`Other`) | ログに残し、表示しない | なし |

## 3. エージェント→クライアントの要求と通知

| メソッド | Horizon の現状 | 不足 |
|---|---|---|
| `session/update` | 2 節のとおり。読めない通知は黙って捨てる(`client.rs:186-188`) | 2 節 |
| `session/request_permission` | 扱う(`client.rs:212-228, 531-618`)。同じ tool call への新しい要求で前を cancelled にする | 一部(1 節) |
| `elicitation/create` | -32601 で断る。機能を申告していない | 機能なし |
| `elicitation/complete` | 無視 | なし |
| `mcp/message`、`auth/status_update`(unstable) | 断る / 無視 | なし |
| `$/cancel_request` | 無視 | 未実装(#123) |

## 4. クライアントが送るもの

| 送るもの | Horizon の現状 | 不足 |
|---|---|---|
| `initialize` | V2 と info を送り、capabilities は空(`client.rs:164-167`)。答えは `capabilities.session` だけ見る。`protocolVersion` を確かめない | 一部 |
| `session/new` | stdio の MCP と、`instructions` があれば `systemPrompt` を、申告を見ずに送る(`client.rs:315-322`) | 未実装(MUST) |
| `session/list` | 最後まで辿る | なし |
| `session/resume` | `replayFrom: start`、cwd、MCP を送る。`systemPrompt` は送り直さない(SHOULD)。答えから使うのは commands だけ | 一部 |
| `session/prompt` | テキストの block 1 つ。`idempotencyKey` なし。起動時の prompt(`lib.rs:277-279`)は空を確かめない | 一部(読み直し: `idempotencyKey` は省略してよい。答えが届かなかった prompt を送り直すときの印で、送り直さないクライアントには要らない。不足は空の prompt だけ: "Clients **MUST NOT** send an empty `prompt` array") |
| `session/cancel` | 子への cancel は cancel を申告した子だけ | なし |
| `session/close` | -32002 を成功とみなせない | 一部 |
| `session/set_config_option` | 申告された option から選ぶ。読み取り専用のモードは例外。答えを捨てる | 一部 |
| `terminal/cancel` | 申告された terminal だけ。`sessionId` にワークスペースの id を送る(`client.rs:675`) | 一部 |
| `tool_call/cancel`、`session/delete`・`fork`・`options`・`status`・`set_title`・`archive`、`auth/*` | 送らない | 機能なし |
