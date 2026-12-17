# 拡張が使う API の鍵の置き場所と使い方の調査(2026-12-13)

## 問い

拡張(`plugins/flows`)が外の API を呼ぶときの鍵を、どこに保管し、誰がリクエストに載せるか。既製の保管庫や、鍵を差し込む既製品に、Horizon に組み込めるもの、拡張から使えるものがあるか。

この文書は観察の記録である。採った形は [../task-workflow-design.md](../task-workflow-design.md) の「拡張が外へ出る経路と鍵」にある。

## 出典の確かさの印

- **[A]**: サブエージェント 3 体(Opus)が 2026-12-12 に一次資料(公式文書、ソースコード、issue)を読んだ報告による。私は読み直していない。
- **[V]**: 私が一次資料かコードを読んで確かめたもの。
- **[S]**: 掲示板や第三者のページによるもの。

macOS での挙動は、どれも動かして確かめていない。

## 鍵を差し込む既製品

対象: Fly Tokenizer、Envoy の `credential_injector`、Infisical Agent Vault、OneCLI、agentcage、Vultrino、iron-proxy、CyberArk Secretless Broker、Anthropic の srt、Codex の network-proxy、Docker sbx、E2B、Daytona、Deno、Modal、Vercel、LLM のゲートウェイ各種。

- どれも、隔離した環境から出る TLS の通信を途中で開いて鍵を載せるためのものである。Horizon では、拡張のリクエストをホスト(wasmtime の側)が平文で受け取るので、開く部分が要らない。そのまま採れるものは無かった。[A]
- 個別の事情: Envoy の `credential_injector` は alpha で、既定では既存のヘッダーを上書きしない。Infisical Agent Vault の公開リポジトリは deprecated で、後継は Infisical の組織が要る。CyberArk Secretless Broker は呼び出し元を認証しない。[A]
- 共通していた規則: 鍵は https のホスト(とポート)に正確に結び付ける。載せるのはヘッダーだけ。結び付けたヘッダーを、中の側は設定できない。照合は実際につなぐ先で行う。鍵を載せたリクエストではリダイレクトを追わない。設定が無ければ送らない。経路や区切りに関わるヘッダーには載せない。[A]
- wasm の実行環境で近いもの: wasmCloud の `wash-runtime` v2.13.0(置き場所の文字列を鍵に入れ替える。`wasmcloud:credential-broker/http-client`)。wasmtime 48 に固定で、中身は非公開の API、公開から 10 日ほどだった。Spin の SIP 026 には、ホストが鍵を差し込む仕組みは無い。`wasi:config` は値を中へ渡すもので、中から見えない秘密の issue は open のままである。[A]
- `wasmtime-wasi-http` 51.0.1 の `WasiHttpHooks` には、送る直前のリクエストを受け取る `send_request` と、中の側に禁じるヘッダーを決める `forbidden_header_filter` がある(`src/ctx.rs`)。[V]

## 保管庫

どの保管庫も、鍵を「見せる」ことしかできない。Bearer の鍵は、見せずに使わせることができない。[A]

| 保管庫 | 取り出し方 | 開く作業を誰が行うか |
|---|---|---|
| Secret Service(gnome-keyring、ksecretd、KeePassXC、oo7) | D-Bus。コマンドは `secret-tool lookup` | デーモンが自分の窓で尋ねる [A] |
| XDG Secret portal | アプリごとの秘密を 1 つ渡す。保管庫そのものではない | — [A] |
| macOS Keychain | `security`(`-i` で鍵を引数に出さない) | OS。ACL の挙動は未確認 [A] |
| 1Password | `op read`、`op inject`。サービスアカウントは `OP_SERVICE_ACCOUNT_TOKEN` | デスクトップアプリ。承認は端末と開始時刻で覚える [A]。端末が無いと実行のたびに尋ねられるという報告がある(2026 年、公式文書は見つからない)[S] |
| Bitwarden(公式 `bw`) | `bw unlock --raw` がセッションキーを出し、`--session` か `BW_SESSION` で `bw get` に渡す。キーは `bw lock` か `bw logout` まで有効 [A] | 下の項 |
| `rbw`(Bitwarden の非公式クライアント) | `rbw get` | `rbw-agent` と pinentry [A] |
| KeePassXC | Secret Service 連携、ブラウザー向けの `keepassxc-proxy`。`keepassxc-cli` は実行のたびにマスターパスワードが要る [A] | Secret Service 連携では KeePassXC が窓で尋ねる。尋ねずに失敗する報告もある [S] |
| `pass`、gopass、passage | コマンド | gpg-agent と pinentry [A] |
| Vault / OpenBao、Doppler | トークンを持つ CLI | — [A] |

ほかに、SOPS / age、secretspec(Rust のライブラリ、約 35 の保管庫に対応)、fnox、varlock を見た。[A]

**Bitwarden の公式 CLI とデスクトップアプリ。** `bw unlock` をパスワード無しで実行すると、起動中のデスクトップアプリ経由で開くことを先に試みる。Bitwarden Desktop 2026.9.0 以上で、同じアカウントの biometric unlock が有効なことが条件。パスワードを渡したとき、`--passwordenv` / `--passwordfile` のとき、`BW_NOINTERACTION=true` のときは試みない。端末の有無は見ていない。失敗か取り消しで、マスターパスワードの問い合わせに落ちる(`bitwarden/clients` の `apps/cli/README.md` と `apps/cli/src/key-management/commands/unlock.command.ts`、main、2026-12-13)。[V] どの CLI のリリースから入っているか、Linux での条件、実行のたびに尋ねるかは見ていない。別実装の PR #18273 は閉じられ、マージされていない。[V]

**汎用の保管庫を拡張が直接使うときの共通の危険。** 保管庫のコマンドを起動できる拡張は、その保管庫の中身をすべて読める。[A]

## 鍵を渡すための取り決め

- `git credential`(fill / approve / reject): ユーザー名が必須。libsecret と osxkeychain の helper は `authtype` を残さない。Linux には既定の helper が無く、Debian / Ubuntu は libsecret の helper をソースでしか配らない。`approve` は helper が無いと黙って何もしない。`fill` は引き継いだ端末に尋ねるか、失敗する。`credential.interactive` は git 2.47 以上。作業ディレクトリのリポジトリの設定に従う。仲立ちに使うと、git の認証情報をすべて読めてしまう。[A]
- Docker の credential helper: 標準入力に JSON。入っている環境が少ない。Cargo の credential provider は流用できない。[A]
- 設定にコマンドを書く慣習(restic、borg、msmtp、mbsync の `password_command` の類、cargo の `token-from-stdout`、AWS の `credential_process`): 最も広く使われている。読むだけで、何を読むかは使う人が書く。[A]

## Horizon の側で確かめたこと

- `keyring` 4.2.0 はコマンドを実行しない。Linux は D-Bus の Secret Service(zbus)、macOS は Security framework の FFI。[V]
- `process.start` で起こしたプログラムは、Horizon の環境変数と作業ディレクトリを引き継ぐ。標準入出力はパイプで、端末は割り当てない(Horizon が端末から起動されていれば、その端末を引き継ぐ)。wit の `process` には、終了コード、強制終了、環境変数や作業ディレクトリの指定が無い(`src/agent_program.rs`、`crates/horizon-ui/wit/plugin.wit`)。[V]
- 拡張が提供する interface では、呼び出した拡張がどれかは提供する側に伝わらない。運べる stream は文字列のものだけ(`src/provided.rs`)。[V]
- `age` 0.13.0 と `keepass` 0.18.7 は `wasm32-wasip2` で `cargo check` が通る(動かしてはいない)。[V]
