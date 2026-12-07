# ACP v2 のエージェントとしての準拠の洗い出し(2026-12-07)

ACP v2 がエージェントに求めることと、`horizon-agent`(`agent/`)が実装していることの対照。
クライアントの側は `acp-v2-client-conformance-2026-12-05.md`。どれを直すかの判断は board(#146)に置く。

## 確かめ方と確かさ

- 対象のコード: main 8dee006d。ACP は SDK `agent-client-protocol` 5.6.1(schema 1.22.0、
  feature `unstable_protocol_v2`)の上にある。
- 仕様: ACP のリポジトリの `docs/protocol/v2/*.mdx`、schema 1.22.0 のリリースのコミット
  (065b5795)のもの。`schema.mdx` と `migration.mdx` は読んでいない。`draft/` も読んでいない。
- 仕様の文の抜き出しは調査役のエージェント 3 つが行った(エージェントに向けた文を、原文の引用と
  当てはまる条件つきで 1,300 件ほど)。そのうち MUST・SHOULD の付いた文を私が読み、下の表に
  載せた行は、条件の読み方を引用の文で確かめた。読んだのは、Horizon が実装している範囲のページの
  全部(overview・initialization・transports・session-setup・session-list・session-delete・
  session-config-options・prompt-lifecycle・cancellation・error・content・tool-calls・subagents・
  extensibility・security)。実装していない機能のページ(agent-plan・slash-commands・elicitation・
  authentication)は、表 4 に書いた決まりを拾っただけで、全部は読んでいない。キーワードの付いていない
  文(「Agents reject …」のような記述)は、下の表に関わるものだけを読んだ。
- Horizon の現状の確かさは 3 種類で書く。
  - [実行]: ビルドした `horizon-agent` に要求を 1 件ずつ送って、答えを見た。
  - [検証]: コードを読んで確かめた。動かしてはいない。
  - [未確認]: 確かめていない。
- 表の「Horizon の現状」は 8dee006d のもの。その後に直した行には、太字で「直した」と書き足す。
- 「強さ」の欄は仕様の語のまま。「明記なし」は、キーワードのない記述。

パスの略: `requests.rs` = `agent/src/acp/requests.rs`、`turns.rs` = `agent/src/acp/turns.rs`、
`updates.rs` = `agent/src/acp/updates.rs`、`given.rs` = `agent/src/acp/given.rs`、
`prompt.rs` = `agent/src/acp/prompt.rs`、`tasks.rs` = `agent/src/acp/tasks.rs`、
`mod.rs` = `agent/src/acp/mod.rs`。

## 1. 仕様と違うもの(MUST)

| # | 仕様の要求(ページ:行) | Horizon の現状 |
|---|---|---|
| 1 | "The Agent **MUST** respond successfully once the message is inserted … and **MUST NOT** do so before insertion."(prompt-lifecycle:346)。挿入の前に断るなら "**MUST** return a JSON-RPC error response"(:428) | [検証] `session/prompt` は依頼を仕事の列に入れた時点で `messageId` を返す(`requests.rs` の `Answers<PromptRequest>`)。会話への記録はその後、ターンの番が来てから(`turns.rs` の `input`)。記録に失敗しても、応答はもう成功で返っている。**直した(作業 2): 応答は、会話に記録したときに返す。記録できなければエラーを返す** |
| 2 | `session/cancel` で、まだ挿入していない依頼は "The Agent **MUST** answer the covered prompts with `-32800`"(prompt-lifecycle:1263)。`session/close` でも同じ(session-setup:468) | [検証] 待っている依頼は列から捨てる(`mod.rs` の `Session::cancel`)。応答は 1 のとおり成功で返した後なので、クライアントには「受け付けられたが現れない依頼」になる。**直した(作業 2): 列から捨てる依頼に `-32800` を返す** |
| 3 | "Agents that advertise `capabilities.session` **MUST** support the key."(prompt-lifecycle:454)。記録した key の依頼を二度挿入しない(:472)、不正な値は `-32602`(:456)、保持する間は再起動をまたいで覚える(:480) | [検証] `idempotencyKey` を読んでいない(`agent/src` に該当なし)。同じ key の依頼は二度挿入される。**直した(作業 2): メッセージの id を key から決め、列か記録に同じ id があれば二度目を入れずに同じ `messageId` を返す。別のプロセスでも記録から分かる** |
| 4 | "Agents **MUST** reject a prompt containing a content type that is neither baseline (`text`, `resource_link`) nor advertised, or that they don't understand with `-32602`, without inserting it."(prompt-lifecycle:328、content:36) | [検証] `image` と `audio` は `-32602` で断る。知らない種類の block は黙って落として、残りを受け付ける(`prompt.rs` の `_ => {}`)。**直した(作業 1): 知らない種類の block は `-32602` で断る** |
| 5 | "If a session-scoped request names a session that does not exist or is not active on the connection, the Agent **MUST** respond with `-32002` and set `data.sessionId` to the requested ID."(error:56) | [実行] `session/prompt` は `-32602`「no session nope here」、`session/resume` は `-32602`「no session nope」。`data` はない。`session/set_config_option` と `terminal/cancel` も同じ経路(`requests.rs` の `holding`)。**直した(作業 1): `-32002` と `data.sessionId` を返す** |
| 6 | "Agents **MUST** reject a request with a transport they don't support with `-32602`, including a transport they did not advertise"(session-setup:620) | [実行] `http` の MCP サーバーを渡した `session/new` は成功し、notice で「受け取らない」と知らせる(`given.rs`)。**直した(作業 1): `-32602` で断り、セッションを作らない** |
| 7 | "For every successful resume, the Agent **MUST** send a current `state_update` after any requested history replay and before the resume response."(session-setup:415、prompt-lifecycle:1129) | [検証] 状態を送るのは、ターンが動いておらず承認待ちもないときだけ(`idle`)。ターンが動いているとき、承認待ちの呼び出しを尋ね直すときは、応答の前に状態を送らない(`requests.rs` の `Answers<ResumeSessionRequest>`)。**直した(作業 3): 応答の前に必ず状態を送る。動いていれば最後に伝えた状態、尋ね直すなら `running`、どちらでもなければ `idle`** |
| 8 | "From the time the Agent receives the replay request until it sends `replay_complete`, each `session/update` it sends for that session **MUST** be replayed history."(session-setup:373) | [検証] resume は、履歴の前に `config_option_update` を送る。モデルの一覧を読み終えたときの `config_option_update` も、この間に届きうる。**直した(作業 3): 送り直しの間はほかの更新を取り置き、`replay_complete` の後に送る。`config_option_update` もその後** |
| 9 | `session/close`: "the Agent **MUST** send the final updates for that work and the idle `state_update` with `stopReason: "cancelled"` before responding successfully"(session-setup:466)、"Before responding to `session/close`, the Agent **MUST** cancel every pending permission request … with `$/cancel_request`"(:464) | [検証] close はターンに止めるよう伝えて、すぐに応答する。最後の更新、`idle(cancelled)`、`$/cancel_request` は応答の後に出る。**直した(作業 3): close の応答は、ターンが止まって最後の更新と `idle(cancelled)` を送った後に返す** |
| 10 | "A notice **MUST NOT** carry information required for … fatal-error reporting."(prompt-lifecycle:704)。失敗は "`error` field beside `stopReason`, which the Agent **SHOULD** include"(:1041) | [検証] ターンが失敗した理由は notice(「The turn failed」)だけに載る。`idle` の `stopReason` は `error` だが、`error` の欄は付けていない(`updates.rs` の `failure`・`idle`)。**直した(作業 4): 理由は `idle` の `error` の欄に載せ、notice は送らない** |
| 11 | "When foreground work ends, the Agent **MUST** report `idle`"(prompt-lifecycle:164)。子も自分の状態を報告する(subagents:331 は親への写しを SHOULD とする) | [検証] `task` の子のセッションには `running` を送るが、終わったときの `idle` は送らない。親の `subagent_update` には `idle` を載せる(`tasks.rs` の `run_task`)。**直した(作業 4): 子のセッションにも、終わったときに `idle` と stop reason を送る** |
| 12 | "Agents **MUST** return `-32602` if the cursor is invalid"(session-list:157) | [実行] `cursor` を読まない。でたらめな値でも一覧を返す。**直した(作業 1): cursor の付いた要求は `-32602` で断る(一覧は一度に全部返すので、渡した cursor はない)** |
| 13 | "if the Agent cannot apply a supplied `systemPrompt`, it **MUST** return an error and **MUST NOT** create or resume the session."(session-setup:556)。resume では "When it differs, the Agent **SHOULD** apply it"(:555) | [検証] `session/resume` の `systemPrompt` は読まずに捨てる(適用もしないし、エラーにもしない)。エージェントの拡張は resume でも送っている。`session/new` は読んで適用する。**直した(作業 3): resume の `systemPrompt` を読み、記録の指示文と違えば次のターンから差し替える。受け取れない形は `-32602` で、resume しない** |
| 14 | "When foreground work starts, the Agent **MUST** report `running`"(prompt-lifecycle:162) | [検証] モデルが設定されていないなど、machine を回す前に失敗したターンは、`running` を送らずに `idle(error)` になる(`turns.rs` の `settle`)。**直した(作業 4): 失敗しうることを始める前に `running` を送る** |

## 2. 仕様と違うもの(SHOULD・明記なし)

| # | 仕様の要求(ページ:行) | 強さ | Horizon の現状 |
|---|---|---|---|
| 15 | 相対パスの `cwd`: "Agents reject a request with a relative `cwd` with `-32602`."(session-setup:599) | 明記なし | [実行] `cwd: "rel/dir"` の `session/new` が成功し、一覧にも相対パスで出る。**直した(作業 1): `session/new`・`session/resume` とも `-32602` で断る** |
| 16 | "Each server `name` **MUST** be unique within `mcpServers`. Agents reject duplicates with `-32602`."(session-setup:622)。相対パスの `command` も `-32602`(:644) | 明記なし | [実行] 同じ名前のサーバーは、セッションを作ったうえで notice になる。相対パスの `command` は [未確認]。**直した(作業 1): 同じ名前、相対パスの `command` とも `-32602` で断る** |
| 17 | 子を名指す要求: "Agents **SHOULD** reject any other request that names a child with `-32602`."(error:60、session-setup:485、subagents:381) | SHOULD | [検証] 動いている子は親と同じ表に入っているので、子の id への `session/prompt`・`session/close`・`session/set_config_option` は普通のセッションとして通る。記録が残っていれば `session/resume` も通る。**直した(2026-12-08): 子を名指す `session/prompt`・`session/set_config_option`・`session/resume`・`session/close` を `-32602` で断る** |
| 18 | "Agents **SHOULD** return the sessions with the most recent activity first."(session-list:112) | SHOULD | [検証] 作った時刻の新しい順(`record::sessions`)。動きのあった順ではない。**直した(2026-12-08): 最後に書き込まれた記録の順に並べる** |
| 19 | `session/list` の `cwd`: "Only sessions whose `cwd` is this same directory are returned."(session-list)。相対パスは `-32602` | 明記なし | [検証] 要求の中身を読まず、全部を返す。**直した(2026-12-08): `cwd` が同じセッションだけを返し、相対パスは `-32602` で断る** |
| 20 | 親から子へのメッセージ: "Agents **SHOULD** report it as an incoming `session_message` in the child's transcript … and **SHOULD NOT** report it as a `user_message`."(prompt-lifecycle:142、subagents:263) | SHOULD | [検証] 子の最初の依頼は、子の会話に user のメッセージとして記録し、クライアントには送らない |
| 21 | "While it is listed, the Agent **SHOULD** keep its output current whenever it can read the process output."(prompt-lifecycle:190)、"Agents **SHOULD** send all output before a concrete `exitStatus`"(tool-calls:582) | SHOULD | [検証] バックグラウンドの terminal の出力(`terminal_output_chunk`、`terminal_update.output`)を送らない。クライアントの側では、この表示は進めないと決めてある(#125) |
| 22 | "Agents **SHOULD** report a child's configuration, when it is available, with `config_option_update` on the child session."(subagents:249) | SHOULD | [検証] 子の設定は送らない |
| 23 | 再開のときの子: "The Agent **SHOULD** also replay the associations and child history it still has."(subagents:471) | SHOULD | [検証] 親の replay に子の履歴は入らない。動いている子の `subagent_update` は送る(`tools/jobs.rs` の `resumed`) |
| 24 | "the Agent **SHOULD** give each of that work's unfinished tool calls a final status."(tool-calls:429、prompt-lifecycle:1070) | SHOULD | [検証] 承認待ちのまま止まった呼び出しは `failed` にする(`turns.rs` の `close_unanswered`)。実行の途中で止められた呼び出しは [未確認]。**確かめた(2026-12-08、[実行]): 実行の途中で止めた `bash` の呼び出しは、`idle(cancelled)` の前に `failed`(「Tool call was interrupted before completing」)を受け取る。その後、取り消しで閉じた呼び出しの status を `cancelled` に変えた** |

## 3. 満たしているもの(確かめたもの)

- **初期化**: 版の選び方(`protocolVersion` が 1 なら `-32022` と `data.requested`・`supported`、
  3 なら 2 を選ぶ、欠けていれば `-32602`)、初期化の前の要求と、ほかの要求の後の `initialize` を
  `-32600` で断る。[実行] どれも SDK がしている。
- **知らないメソッド**: 要求は `-32601`、通知は無視。[実行]
- **`session/resume` の replay**: `replayFrom` がなければ流さない、`start` なら全部を流して
  `replay_complete` を 1 回(空でも)、知らない cursor は `-32602`、notice と過去の
  `config_option_update` は流さない、メッセージの id は記録のものを使う。[検証](テストあり)
- **依頼**: `text` と `resource_link` を受ける。広告した `embeddedContext` を受ける。ターンが動いている
  間の依頼を断らない(列に入れる)。user のメッセージを `user_message` で、応答と同じ `messageId` で
  送る。[検証]
- **状態**: 始まりに `running`、承認待ちで `requires_action`、進めば `running`、終わりに `idle` と
  stop reason。取り消しは `cancelled`。`idle` の前に、そのターンの更新を送り終える。[検証]
- **バックグラウンドの一覧**: 持っているセッションの `state_update` には必ず `background` を付け、
  一覧が変わると状態を送り直す。[検証] 「一覧に載せる前に知らせる・外す前に終わりを知らせる」の順は
  [未確認]。
- **承認**: 取り下げるときの `$/cancel_request`、選ばれた `optionId` が許可のものでなければ実行しない、
  エラーの応答と `cancelled` は許可として扱わない、接続が切れたら許可として扱わない。[検証]
- **ツール呼び出し**: 最初の報告に `title`・`name`・`kind`、場所は絶対パス、diff は `changes` が
  1 件以上、patch は絶対パスで `a/`・`b/` を付けない。[検証]
- **terminal**: `cwd` は絶対パス、終わったら `cancel` の広告を外す。[検証]
- **設定**: `configOptions` を `session/new`・`session/resume` の応答に入れる、
  `session/set_config_option` は全部の一覧を返し、応答の前に `config_option_update` を送る。[検証]
- **MCP サーバー**: 前の要求のサーバーを勝手に戻さない、`cwd` で起こす、起動に失敗したら続けて
  notice で知らせる、`env` の値を記録しない。[検証]
- **`session/close`**: 持っていないセッションでも成功を返す。[実行]
- **stdio**: 入力が閉じたら終わる。標準出力には ACP のメッセージだけを書く。[実行]

## 4. まだない機能

広告していないので、仕様に反してはいない。使うなら、表の「付いてくる決まり」も一緒に要る。

| 機能 | ACP の口 | 付いてくる決まり(主なもの) |
|---|---|---|
| セッションの削除 | `session/delete`、`capabilities.session.delete` | 動いていれば止めてから消す(MUST)。子は `-32602`。ないものを消しても成功(SHOULD) |
| 追加のディレクトリ | `additionalDirectories`、`session.additionalDirectories` | 相対パスは `-32602`(MUST)。ツールの届く範囲の境にする(SHOULD) |
| 画像・音声の依頼 | `capabilities.session.prompt.image`・`audio` | いまは `-32602` で断っている |
| HTTP の MCP サーバー | `session.mcp.http` | `headers` は設定された origin にだけ送る(SHOULD) |
| ツール呼び出しの取り消し | `tool_call/cancel`、呼び出しごとの `capabilities.cancel` | 終わった呼び出しでは広告を外す(SHOULD) |
| 計画 | `plan_update`・`plan_removed` | — |
| 使用量 | `usage_update` | replay では流さない(SHOULD NOT) |
| コマンド | `available_commands_update`、応答の `availableCommands` | 持つなら `session/new`・`session/resume` の応答に入れる(MUST) |
| 人への質問 | `elicitation/create`・`elicitation/complete` | クライアントが広告した mode だけ使う(MUST NOT)。form で秘密を聞かない |
| 認証 | `authMethods`、`auth/login`・`auth/logout` | `authMethods` を返すなら両方を実装する(MUST) |
| 「常に許可」の選択肢 | `allow_always`・`reject_always` | 名前に範囲を書き、範囲を越えて使わない(SHOULD) |
| `command` の承認の subject | `subject.type: "command"` | `cwd` は絶対パス(MUST) |
| セッション間のメッセージ | `session_message`・`session_message_chunk` | 送り手が分からなければ親と決めつけない(MUST NOT) |
| 途中からの replay | `replayFrom` の `start` 以外 | いまは `-32602` で断っている(決まりどおり) |
| terminal の出力 | `terminal_output_chunk`、`terminal_update.output` | 表 2 の 21 |
| 圧縮の途中経過 | `compaction_update` の `in_progress`、`compaction_summary_chunk` | 報告した圧縮には終わりの状態を送る(MUST)。いまは終わりだけ送っている |

schema 1.22.0 の型にはあるが、読んだ仕様のページには説明が見当たらなかった要求: セッションの
fork・archive・unarchive、`session/status`、`session/options`、タイトルの設定、プロバイダの一覧と
設定(`ForkSessionRequest`・`ArchiveSessionRequest`・`UnarchiveSessionRequest`・`SessionStatusRequest`・
`SessionOptionsRequest`・`SetSessionTitleRequest`・`ListProvidersRequest`・`SetProviderRequest`・
`DisableProviderRequest`)。`schema.mdx` を読めば決まりが分かるはずだが、今回は読んでいない。

## 5. 読み方が決まらなかったもの

- **作業場所の変わるセッション**: session-list は "`cwd` is immutable after session setup" と書く。
  Horizon のセッションは worktree に入ると作業場所が変わり、`session/list` はその worktree を
  `cwd` として返し、中身のない `session_info_update` で読み直しを促す。仕様に反するかは、
  「setup の後は変わらない」が決まりなのか説明なのかで変わる(キーワードはない)。
- **`session/close` と `-32002`**: error:56 の決まり(表 1 の 5)を close に当てはめると、
  ないセッションは `-32002` になるが、同じページが close と delete は成功を返す(SHOULD)と書く。
  Horizon は成功を返している。
- **`initialize` の前の通知**: "**MUST** reject them with `-32600` and ignore notifications" の
  「無視する」に MUST がかかるかは読み切れない。SDK がどう扱うかは [未確認]。
- **セキュリティのページの SHOULD**(security:41・50〜52: prompt の中の URI の扱い、信頼できない
  内容を読んだ後に外へ送る前の承認、実行や承認を左右するファイルを書く前の承認): ACP のやりとりでなく
  承認の方針の話で、`docs/agent-approval-design.md` の範囲。今回は突き合わせていない。
