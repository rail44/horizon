# ワークフロー

Status: 草案。オーナーが通読し「この書いている内容には違和感ありません」(2026-12-09)。実装の計画(下の「実装の計画」)は、どこで動かすか、decision model の呼び方、鍵の扱いまでオーナーと合意した(2026-12-15)。順番の 1 から 3 は作った(2026-12-15)。

人が繰り返している手順(エージェントを選ぶ、指示する、止まったら答える、レビューさせる、直させる)を、フローとして書いて Horizon に進めさせる。

他ツールの調査は [research/agent-orchestration-tools-2026-12-08.md](research/agent-orchestration-tools-2026-12-08.md) にある(内容は検証し直していない)。

## 作るもの

1. **フローの定義。** 登場するセッションと、段階のグラフを書いたデータ。
2. **フローを進めるもの。** 定義に従って、セッションを起こし、段階の依頼を送り、ターンが終わったら終わり方を判定して、次の段階へ進める。
3. **フローを始めるツール。** エージェントが、名前か定義そのものを渡してフローを始める。

これだけである。Horizon は、ブランチ、worktree、コマンドの実行、取り込み、承認に関わらない。それらは、フローを書く側が `role` と `prompt` の文章に書き、セッションが自分のツールで行う。

## フローの定義

```toml
description = "1 つの変更を worktree で実装し、レビューを通して main に取り込む。"
start = "implement"

[sessions.implementer]
role = "依頼された変更を、main から作った worktree で実装する。"

[sessions.reviewer]
role = "ブランチの差分を、依頼に照らしてレビューする。ファイルは変えない。"

[steps.implement]
session = "implementer"
prompt = "変更を実装し、コミットする。worktree のパスとブランチを報告する。"
next = "review"

[steps.review]
session = "reviewer"
prompt = "ブランチの差分をレビューする。"
on.pass = { when = "直すべき指摘はない。", next = "gate" }
on.findings = { when = "直すべき指摘がある。", next = "fix" }

[steps.fix]
session = "implementer"
prompt = "レビューの指摘を直してコミットする。"
next = "review"
max = 3

[steps.gate]
session = "implementer"
prompt = "scripts/gate.sh を走らせ、結果を報告する。"
on.ok = { when = "ゲートが通った。", next = "land" }
on.failed = { when = "ゲートが失敗した。", next = "fix" }

[steps.land]
session = "implementer"
prompt = "ブランチを main に fast-forward で取り込む。人の承認を得てから行う。"
```

- `description`: フローが何をするか。フローを選ぶときの材料になる。
- `start`: 最初の段階。
- `[sessions.<名前>]`: 登場するセッション。`role` は役割の文章で、`route` は使うハーネスとモデルの組の名前(省略すると、起こすときに選ぶ)。
- `[steps.<名前>]`: 段階。`session` に、`prompt` を依頼する。同じセッションを指す段階は、コンテキストを引き継ぐ。
- 遷移は、`next = "<段階>"` か、`on.<終わり方> = { when, next }` で書く。`when` は、その終わり方の判定の基準である。どちらもない段階が終わると、フローが終わる。
- `next` に段階を並べると(`next = ["frontend", "backend"]`)、並行して始まる。`join = true` を付けた段階は、並行して始まった分岐がすべて自分に辿り着くのを待つ。並行する段階がどこで作業するかは、`prompt` に書く。
- `max`: その段階を走らせられる回数。戻りの辺のある段階には必須で、使い切ると止まる(下の「止まったとき」)。

定義の誤り(存在しない段階を指す、辿り着けない段階がある、戻りの辺に `max` がない、分岐が合流に辿り着かない)は、始める前に理由を返す。エージェントが書いた定義なら、エージェントが直す。

**置き場。** 決まった形として使うフローは、ユーザーの設定ディレクトリ(`config.toml` と同じ場所)の `flows/<名前>.toml` か、リポジトリの `.horizon/flows/<名前>.toml` に置く。エージェントがその場で書くフローは、同じ構造を、フローを始めるツールの引数に JSON で渡す。

## 進め方

1. 段階に来たら、その段階のセッションに依頼を送る。セッションがまだなければ起こす。依頼は、フロー全体への依頼の文章、段階の `prompt`、直前の段階のセッションの最後の発言をつなげたものである。
2. セッションのターンが終わったら、decision model に、段階の `on` の終わり方のどれに当たるかを聞く(System One の `choice`。`rad-agent` の approval の judge とターン継続の判定が使っているのと同じ種類の問い)。選択肢には、どの段階にも「判断を求めて止まっている」「想定外のことが起きて止まっている」が加わる。
3. 終わり方が決まったら、その遷移先へ進む。

**ハーネスとモデルの選択。** `config.toml` に、ハーネスとモデルの組(route)を、どんな仕事に向くかの文章つきで並べる。セッションを `route` なしで起こすときは、依頼の内容から decision model が 1 つ選ぶ。選べなければ、先頭の組を使う。

**止まったとき。** 判定が「判断を求めている」「想定外」だった、判定の確信が低い、セッションが失敗した、`max` を使い切った、のどれかで、フローはその段階で止まる。フローを始めたセッション(上流のエージェント)に、止まったことと最後の発言を知らせる。フローのセッションは普通の Horizon のセッションなので、人はエージェントビューでそのセッションに直接答えられる。上流のエージェントは、ツールで答えを送れる。答えへのターンが終わったら、もう一度判定する。

**セッションの寿命。** フロー定義に書いたセッションは、そのフローが終わると終わる。フローをまたいでコンテキストを保ちたいセッション(特定のドメインを受け持ち、方針を指示し、レビューするもの)は、`sessions.toml`(置き場はフローと同じ 2 つ)に宣言し、最初の依頼で起こして、以後は同じセッションに依頼する。`route` は必須。依頼が重なったら、来た順に待つ。

**承認。** フローを始める前の承認は、エージェントが会話で計画とフローを示し、人が会話で答えることで行う。取り込みのように承認の要る操作は、セッションが提案し、ハーネスの承認で人が答える。Horizon に承認の仕組みは足さない。

**記録。** どのフローがどの段階にいるか、判定の結果を、プロジェクトごとのログに書く。Horizon が再起動したら、そこから続ける。

## 実装の計画

### どこで動かすか

**フローを進めるものは、新しい拡張 `plugins/flows` に置く。** 定義の読み込み、検証、段階を進める処理は、拡張に依らないクレート `crates/horizon-flow` に置き、セッションなしでテストする。

- 拡張がエージェントのセッションを動かす経路は、すでにある。`horizon-ext:agent/sessions` で、起こす、依頼を送る、メッセージの流れを読む。wiki の拡張が、コメントへの返答に使っている(`plugins/wiki/src/answer.rs`)。
- フロー 1 本を、拡張がホストするセッション(`horizon:ui/hosted-sessions`)にする。ワークスペースが保持している間は拡張が動き、再起動の後は `resume` で戻り、セッションの一覧に今の段階と、人を待っていること(`attention`)が出て、終了の操作が中止になる。
- `rad-agent`(以前の名前は `horizon-agent`)には置かない。1 つのエージェント実装であり、他のハーネスのセッションを動かせない。シェル本体にも置かない。

**decision model は、拡張が自分で呼ぶ。** `rad-agent` を経由しない(オーナー: 「workflowを使いたいだけなのにhorizon-agentの存在を必要とするのはなんだか変」「horizon-agentの側から見ても、acpの境界を越えた機能のためになにかを公開するのはおかしい」)。`rad-agent` の設定(`~/.config/rad-agent/`)も読まない。接続先とモデルは、`plugins/flows` が自分のものを持つ(オーナーの選択、2026-12-12)。鍵は鍵管理の拡張が扱う(次の節)。

- 接続先とモデルは、ユーザーの設定ディレクトリの `flows.toml` に書く。形は `rad-agent` の decision endpoint と同じで、ホストとモデルの名前。System One の経路 `v1/systemone` は、ホストの下に付ける。

  ```toml
  [decision]
  host = "https://api.liquid.ai/decisions"
  model = "d1.3-ultra"
  ```

- リクエストは、拡張が自分で組み立て、鍵管理の拡張に送らせる。oi-kit のクライアント(`oi_kit_providers` の `ApiClient`)は reqwest の上にあり、拡張の中では使わない。

### 拡張が外へ出る経路と鍵

**鍵の保管と利用は、鍵管理の拡張に置く。シェル本体には置かない**(オーナー: 「鍵の保管とか利用も、horizonのコアの機能ではなく、用途によって必要なので拡張に置きたい」)。**鍵管理の拡張は、鍵を返さず、リクエストを代わりに送る**(オーナーの選択、2026-12-13。「秘密を拡張に渡さずに済むのならその方が望ましい」)。`plugins/flows` は鍵を見ず、外へ出る許可も持たない。

決まっていること:

- 鍵そのものは、人が使っている保管庫にある。拡張は保管庫を作らない(暗号化したファイルを拡張が持つ形は、オーナー: 「ただの保管庫の再発明でしかない」。平文のファイルも不可)。
- 鍵管理の拡張は、設定に書かれたコマンドを `process.start` で実行し、標準出力を鍵として使う。restic、borg、msmtp、AWS の `credential_process` と同じ慣習である。保管庫を開く作業(パスワードや生体認証を尋ねること)は、保管庫の側が行う(オーナー: 「保管庫に任せる形でもよい」)。非公式のクライアントは前提にしない(オーナー: 「非公式クライアントは使いたくない」)。
- 鍵ごとにコマンドを使い分けることは、今は要らない(オーナー: 「キーごとにコマンドを使い分けるようなユースケースは一旦無い」)。
- 使う拡張は、宛先と本文を渡す。鍵管理の拡張が、宛先のホストに対応づけた鍵を載せて送り、応答を返す。鍵とホストの対応は鍵管理の拡張の設定にあり、使う側が宛先を変えても、鍵は別のホストへ出ない。

以下の形は、オーナーが「この形でよいです」とした(2026-12-15)。名前はどれも仮である。

- 拡張は `plugins/credentials`。提供する interface は `horizon-ext:credentials/http` で、関数は 1 つ。

  ```wit
  record request  { method: string, url: string, headers: list<tuple<string, string>>, body: string }
  record response { status: u16, headers: list<tuple<string, string>>, body: string }
  send: async func(request: request) -> result<response, string>;
  ```

  本文は値で渡す。拡張の間で運べる stream は文字列のものだけである(`src/provided.rs`)。decision model の要求と応答は小さい JSON なので足りる。
- 設定は、拡張自身の設定(`config.toml` の `[extension.credentials]`、`docs/extension-boundary-design.md` の「An extension's own settings」)。合意の時点では `credentials.toml` としていたが、作るときに既存の拡張の設定に置いた。ユーザーの設定ディレクトリのファイルを拡張に読ませる仕組みは無く、拡張自身の設定はほかの拡張に渡らないため。コマンドは 1 つで、鍵の名前を最後の引数として足して実行する。ホストごとに、鍵の名前を書く。

  ```toml
  [extension.credentials]
  command = ["sh", "-c", 'bw get password "$1" --session "$(bw unlock --raw)"', "sh"]

  [extension.credentials.hosts]
  "api.liquid.ai" = "liquid"
  "api.deepinfra.com" = "deepinfra"
  ```

- 鍵は `Authorization: Bearer` に入れる。使う側が `Authorization` を付けていたら、送らずに断る。表に無いホストへは送らない。リダイレクトは追わない。https だけを送る。
- コマンドの出力は持ち越さず、送るたびに実行する。持ち越すのは、尋ねられる回数が実際に困るとわかってからにする。
- `process` には終了コードを知る手段がない(`crates/horizon-ui/wit/plugin.wit`)。出力が空なら失敗として扱う。

**鍵管理の拡張は、標準の `wasi:http` でリクエストを出す。宛先ごとの許可は、シェルが `wasmtime-wasi-http` のフックで行う。** 独自の `horizon:ui/network` の `fetch`(https の GET だけ)は、これに置き換える。標準のインターフェースを捨てることは、オーナーは承認していなかった(2026-12-12)。鍵の差し込みは、フックでは行わない。

フックは `WasiHttpHooks`(`wasmtime-wasi-http` 51.0.1 の `src/ctx.rs`。Horizon の wasmtime と同じ版)で、シェルが実装する。

- `send_request` は、拡張が出した `http::Request`(URL、メソッド、ヘッダー、本文)を送る直前に受け取り、Future を返す。この中で、宛先のホストが許可されているかを見て、されていなければ人に聞いて待つ。答えは今と同じく `config.toml` の `[grants.extension.<名前>]` の `fetch` に残す。実際に送るのは、同じクレートの `default_send_request` に任せる。
- `is_supported_scheme` で、https だけを通す。
- `default_send_request` はリダイレクトを追わない。拡張が次の URL に出し直すので、行き先のホストごとの許可は、そのたびにフックを通ることで保たれる。

許可は、鍵管理の拡張の下に付く。

```toml
[grants.extension.credentials]
fetch = ["api.liquid.ai", "api.deepinfra.com"]
start = ["sh"]
```

わかっている制約:

- 提供する側は、呼び出した拡張がどれかを知らされない(`src/provided.rs`)。`uses` に `credentials` を書いた拡張は、どれも同じ鍵で、その鍵のホストへ送れる。拡張ごとに使える鍵を分けるなら、シェルが呼び出し元を伝える仕組みが要る。要る拡張が出るまで作らない。
- 起動の許可はプログラムの名前の単位である。上の例では `sh` を許すので、鍵管理の拡張は `sh` で何でも実行できる。`command` を `["bw-key", …]` のような自分のスクリプトにすれば、許可はそのスクリプトに絞れる。
- `Authorization: Bearer` 以外の入れ方(`x-api-key` など)、同じホストに用途で別の鍵を送ることは、要る拡張が出るまで作らない。

確かめていないこと:

- 保管庫のコマンドを `process.start` から実行して、保管庫が尋ねる窓が出ること。`process.start` で起こしたプログラムは Horizon の環境変数を引き継ぐので、デスクトップの窓は出せるはずだが、動かしていない。端末に尋ねるコマンドは、尋ねる先が無く失敗する。
- Bitwarden の公式 CLI は、`bw unlock` をパスワード無しで実行すると、起動中のデスクトップアプリ経由で開くことを先に試みる(`bitwarden/clients` の `apps/cli/README.md` と `apps/cli/src/key-management/commands/unlock.command.ts`、main、2026-12-13 に読んだ。Bitwarden Desktop 2026.9.0 以上で biometric unlock が有効なこと。端末の有無は見ていない)。どの CLI のリリースから入っているか、Linux で biometric unlock を有効にする条件、実行のたびにデスクトップアプリが尋ねるかは見ていない。

確かめたこと:

- 拡張は p3 の `wasi:http`(`wasi:http/client@0.3.0`)を、wit-bindgen 0.64 の生成で呼ぶ(SDK の `crates/horizon-ui/src/guest/http.rs`)。シェルは `wasmtime_wasi_http::p3::add_to_linker` でリンクする(`src/plugin_host/link.rs`)。作って確かめた(2026-12-15)。
- シェルは拡張を tokio のランタイムなしで poll する。`default_send_request` は専用のランタイムの上で動かし、接続もそこで進める(`src/outbound.rs`)。tokio のランタイムが無いスレッドから、実際の https の GET が通ることを、使い捨てのホストで確かめた(2026-12-15)。
- 依存に `wasmtime-wasi-http` と、hyper、tokio-rustls、rustls が加わり、`ureq` が外れた。

保管庫と、鍵を差し込む既製品の調査は [research/extension-credentials-2026-12-13.md](research/extension-credentials-2026-12-13.md) にある。

### 順番

1. **`wasi:http` をフックつきでリンクする。** ホストごとの許可をフックに移し、`network.fetch` を使っている拡張(`plugins/agent` のレジストリの取得)を `wasi:http` に書き換え、`horizon:ui/network` と `src/fetch.rs` を消す。作った(2026-12-15)。拒んだ要求は `wasi:http` の `http-request-denied` で失敗し、理由は拡張に伝わらない。
2. **鍵管理の拡張。** 設定のコマンドで鍵を得て、対応づけたホストへのリクエストに載せて送る。作った(2026-12-15、`plugins/credentials`。使う側の SDK に `horizon_ui::guest::http::send` を足した)。
3. **`horizon-ext:agent/sessions` の `session-start` に、ハーネスを選ぶ欄を足す。** `hosted-sessions` の `session-start` には、すでに `variant` がある。 作った(2026-12-15)。欄は `agent` で、拡張の設定(`[extension.agent.agents.<名前>]`)の名前を取る。無ければ既定のエージェント。設定に無い名前は断る。モデルは、始めた後に `set-option` で選ぶ。
4. **`crates/horizon-flow` と `plugins/flows`。** 直列の段階、`on` の分岐、`max` を持つフローを、最後まで進める。テストは、台本どおりに動くエージェント(`crates/horizon-scripted-agent`)で行う。
5. **始める経路。** CLI と、エージェント向けの MCP のツール。
6. **止まったとき。** 一覧に出し、人が答えた後に判定し直す。
7. **並行と合流。**
8. **ハーネスとモデルの選択(route)。**
9. **フローをまたぐセッション(`sessions.toml`)。**
10. **上流のエージェントへの通知。** MCP サーバーは、自分がどのセッションに付いているかを知らない(`src/agent_program.rs` が `HORIZON_SESSION_ID` を外している)。フローを始めたセッションを特定する仕組みが要る。それまでは、止まったフローには人が答える。

## 前提にしたオーナーの言葉

- 「難易度や種別に応じて適切なエージェントとモデルが選択された状態で、レビューや取り込みまでワークフロー化したい」
- 書けるようにしたいフロー: 「タスクの開始、適切なエージェントとモデルへのルーティング」「判断や想定外が生じた場合の人間、もしくは上流のエージェントへの差し戻し」「実装後の別セッションによるレビュー」「mainもしくはトピックブランチへの取り込み後、自身に依存していたタスクの開始」「上記の内容を、分解していたタスクを依存関係を元に、可能な範囲で並列実行」
- 「classifierが近いですね」「ワークフローの中でエージェントを起動したタイミングで、用いるハーネスとモデルを選択するような形」
- 「機構として柔軟にフローを定義できるといい」「ある程度構造として書ける形」
- 「判定の基準と遷移先がセットになっていた方が自然」
- 「セッションは、予め定義しておいた方が、登場人物が自明でよいかも」。寿命は「aもbもある」(単発のものと、ドメインのコンテキストを保つもの)
- 「決まった形として用いる場面もあれば、エージェントが計画のなかで動的にフローを記述し、それを承認して作業に入る場面もある」
- 「ユーザーレベルのフローも置き場が欲しい」
- 「フローはタスクの登録時に選ぶのではなく、それを進める時に選択するイメージ」
- 「(トピックブランチを)どう準備するかというのもワークフローの仕組みを定義して用いる側の興味の話であって、それが実現できるのなら機構を足す必要がない」
- 「普通に、明示的な承認と共にエージェントがコマンドを提案すればいい」
- 「コマンドという種別を消したほうがいいのでは」
- 「一旦仕様としてはミニマルにしたい」「全体的に作ろうとしているものに対して話が大げさすぎる印象」
- 「今、タスクの話が出てくる段階でない」
- 「鍵の保管とか利用も、horizonのコアの機能ではなく、用途によって必要なので拡張に置きたい」「秘密を拡張に渡さずに済むのならその方が望ましい」「非公式クライアントは使いたくない」「保管庫に任せる形でもよい」

## まだ決めていないこと

- **タスク。** タスクの管理、依存していたタスクの開始、分解と並行。今は扱わない。ボードはゼロベースで考えてよい。
- **名前。** フロー、段階、計画してフローを始める役。
- 判定の確信の閾値。フローをまたぐセッションのコンテキストが膨らんだときの扱い。止まったフローを人に知らせる方法。

## 確かめた事実

- ACP(`agent-client-protocol-schema` 1.22.0)には、セッションが作業ディレクトリを移ったことをクライアントに伝える欄がない。Horizon は、セッションがどの worktree にいるかを標準の経路では知れない。
- `rad-agent` の `auto` モードでは、承認の要る呼び出しを先に judge が判定し、通せば人に聞かない(`agent/src/approval.rs` の `check`)。取り込みを必ず人に聞かせたいなら、そのセッションを `ask` モードにする。
- `rad-agent` の `worktree_enter` は、新しい worktree を作るだけで、既存の worktree には入れない(`agent/src/tools/worktree.rs` の `enter`)。Claude Code の `EnterWorktree` は `path` で既存の worktree に入れる。別のセッションが作った worktree でレビューや修正をするフローは、`rad-agent` では今は書けない(差分を読むだけなら、主チェックアウトから `git diff` で読める)。
- `horizon-ext:agent/sessions` の `session-start` には、ハーネスを選ぶ欄 `agent` がある(`plugins/agent/wit/sessions.wit`。2026-12-15 に足した)。
