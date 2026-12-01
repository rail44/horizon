# エージェントランタイムを oi-kit の上に組む

Status: 方針。実装は未着手。未決は末尾。読んだのは goose のリポジトリ(`github.com/aaif-goose/goose`)の commit 8c075f5(2026-12-01)にある `crates/oi-kit-agent`(crates.io では 0.1.0-alpha.16)と、その周りの `oi-kit-provider-types`・`oi-kit-providers`・`goose`。ビルドと実行はしていない。

## 目的

エージェントのツール・メモリ・承認・サンドボックスの振る舞いを入れ替えて試せる、モジュラーなエージェントを、Horizon の ACP ビュー(`plugins/agent`)から動かす。

## 形

- **ループ**: `oi-kit-agent` の `StateMachine`。エージェントランタイム(`horizon-agent-acp`)が、セッションを作るときに `Step` の列(operation の並びと、最後の inference)をコードで組む。
- **プロバイダ**: `oi-kit-providers`(anthropic・openai・openai_compatible・ollama・openrouter・google など)と、`oi-kit-provider-types` の `Provider` trait。`rig-core` は使わない。
- **ツール**: rmcp のツール型(`SyncTool`・`AsyncTool`)と、セッションごとに変わるツールの `ToolProvider<S>`。定義と実行は一つのツールにまとまる。実行は `ToolOperation` の形に従う。一つの応答の tool call を順に待ち、結果をまとめて一つのメッセージにする。tool call の並列の実行と、結果を後から届ける形(今の `tools::tool::Dispatch::Spawned`)は持たない。
- **承認**: `ToolApproval` の `check` が、一つの応答の tool call をまとめて、セッションと会話を見て Allow・Deny・Ask を返す。Ask では確認の要求を会話に書いてターンを止め、答えも会話に書く。保留中の承認は会話に残るので、ランタイムを立て直しても残る。
- **版**: oi-kit の alpha の版を追う。

## ACP が境

設定はエージェントランタイムのものとする。Horizon は、ランタイムが ACP の session config option として出すものを表示し、`session/set_config_option` で変える。今のモデルと読み取り専用のツールの選択と同じ口である(`horizon-agent-host/src/hub.rs` の `session_model_options`・`set_config_option`)。Horizon の側には、エージェントの設定を持つ仕組みを置かない。

最初は operation の並びをコードで組む。ランタイムで使う機構を実行時に切り替えられるようにするのは後の段階で、そのときも切り替えは同じ config option の口に載せる。

## oi-kit にある拡張点

| 試す対象 | 差し込む口 |
|---|---|
| ループの流れ | `Operation`。列の上から試し、最初に当てはまったものの効果を保存して、また頭から回る。継続・最大ターン数・再試行・途中の入力(`SteerOperation`)・エラーで止める(`ExitOnErrorOperation`)は、どれも operation |
| ツール | `ToolOperation` への登録、`ToolProvider<S>`。MCP サーバー(stdio・streamable HTTP)は `ExtensionOperation` が載せ、`ExtensionSource` で提示するツール(`tools`)・実行してよいか(`accepts`)・結果の加工(`decorate`)・prompt の節を変える |
| 承認 | `ToolApproval`(`check`・`on_confirmation`)。`ToolApprovalOperation` は一つの `ToolApproval` を取るので、方針を重ねるときはそれらを束ねる `ToolApproval` を書く |
| メモリと文脈 | operation の `prompt_parts`(system prompt の名前付きの節)・`moim_parts`(要求ごとの文脈)・`run`(メッセージの追記)。圧縮は `CompactionOperation`(要約のモデルとトークンの見積もりを差し替える)。skill は `SkillSource` |
| 要求 | `InferenceRequestPreparer`(送る system prompt・ツール・追加のメッセージ)。先頭部分の固定(`agent-core-extension-design.md` の「解決」の段)はここに置ける |
| 記録と観測 | 会話の読み込みは `SessionLoader`、効果の保存は `EffectHandler` で、どちらもランタイムの実装。途中の出力は `Emitter` のイベント |

実行時に足せるのは MCP サーバーだけで、ほかはコードで組む。

サンドボックスは oi-kit にも goose にも無い(goose の shell は Flatpak の中からホストで動かす扱いだけ)。Fence による `bash` の封じ込め(`docs/sandbox-runtime-design.md`)は、ランタイムのツールと承認の実装として持つ。

goose 本体(`goose` crate)にある hooks(Open Plugins の形式のコマンド)・plugin の読み込み・承認のモード(Approve・SmartApprove)・LLM による権限の判定・検査器(`security/`)は oi-kit の外にあり、oi-kit を使っても付いてこない。

## 今の設計との関係

`docs/agent-core-extension-design.md` の「段」(`modules::SessionModule`)と「ツール」(`tools::tool::Tool`)は、ここの operation・`ToolProvider`・`ToolApproval` に置き換わる。同じ文書の「会話とセッション」(会話の木、分岐、ファイルの記録)をどう載せるかは、下の未決に含む。

## 未決

- **移行の進め方**: 今の `horizon-agent`・`horizon-agent-host` を oi-kit の上へ順に移すか、新しく組んで置き換えるか。
- **保存の形**: JSONL の event log・会話の木・DuckDB の projection を残して `SessionLoader`・`EffectHandler` として実装するか、oi-kit のメッセージを中心にした形に寄せるか。
- **Horizon 固有の機能の移し先**: judge、継続の判断(decision model)、clearing、Fence の `bash`、`worktree_enter`、fork と cursor、`task` の子、クライアントが渡すツール、先頭部分の固定を、どの operation・ツール・承認にするか。
- **実行時の切り替えの形**: どの機構を config option として出すか。
