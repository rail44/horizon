# 外部プロセスの Blitz 文書を拡張ビューに映すとき、表示以外に要るもの(2026-12-16)

観察の記録。判断は含めない。対象は二つ。

- Horizon の端末(`horizon-terminald` とホストのビュー)が、表示以外のものをどう扱っているか。
- 上流の Blitz(`DioxusLabs/blitz` main、`65464e98`、2026-12-16)を窓なしで動かすとき、文書がホストに何を求め、それをどの API で出すか。

先例として Kitesurf(`cloudflare/kitesurf` `7c95cf2`)の遠隔シーンの扱いも並べる。
行番号はそれぞれの版のもの。Blitz のパスは clone の根から、Horizon のパスはこのリポジトリの根から書く。

## 端末は描画の記述を送っていない

`horizon-terminald` がビューへ送るのは、端末の状態のスナップショット(`State`)と、その後にデーモンの端末が受け取ったバイト列(`Output`)だけ。
ビューは同じ `TerminalCore` を手元に持ち、そこへ流れを取り込んで、描くフレームを手元から読む。

- `crates/horizon-terminal-core/src/wire.rs:132-138`: 「There are no frames: a client draws from a terminal of its own.」
- `docs/terminal-stream-design.md:9-20`: デーモンはフレームを作らず、ワイヤにもフレームはない。理由は、libghostty-vt の描画用の状態が同じプロセスの端末からしか作れないため。
- 以前の版(ワイヤ v11)はフレームのスナップショットを送っていた(`crates/horizon-wire/src/channels.rs:84-99`)。

このため、端末では表示以外のほぼ全部がホストの手元で済む。

| 項目 | 端末での扱い | 出典 |
|---|---|---|
| 履歴のスクロール | 手元の端末のビューポートを動かす。デーモンへの往復なし | `src/terminal/input.rs:167-177`、`src/terminal/session.rs:229-237` |
| 当たり判定 | ホストがビューの寸法から位置をセルに直す | `src/terminal/input.rs:293-317` |
| 選択とコピー | 手元の端末が選択を持ち、文字列も手元から取る | `src/terminal/session.rs:194-216` |
| IME | 変換中の文字列をホストが描き、キャレットの矩形を手元のカーソル位置から計算して `set_ime_cursor_area` に渡す | `src/terminal/mod.rs:367-378`、`src/terminal/paint.rs:799-818`、`crates/horizon-ui/src/input_method.rs:60-93` |
| 文字の整形 | ホストの parley。フォントはワイヤを越えない | `src/terminal/shaping.rs:23-63` |
| キー | 作業領域の捕捉段階でコマンドの組み合わせを先に取り、残りを手元の端末でバイト列にして送る | `src/workspace/mod.rs:1432-1434`、`src/workspace/keys.rs:16-76`、`src/terminal/input.rs:30-54` |
| リサイズ | ホストが寸法を送り、デーモンが流れの該当位置に `Resized` を挟む。「この大きさで並べた」と「このフレームはその大きさ」を対にする仕組みはない | `src/terminal/mod.rs:414-428`、`crates/horizon-terminal-core/src/session_loop.rs:466-473` |
| 送り過ぎの抑え | 未確認のバイトが 2 MiB を超えると送信を止め、追いついたら状態を送り直す | `session_loop.rs:118, 169-208` |
| 隠れたペイン | `StopState` で流れを止め、手元の端末を捨てる。再表示で `WantState` | `src/terminal/session.rs:158-173` |
| デーモンの停止 | 全セッションに `Error` が届くが、ビューは表示しない。最後のフレームが残る | `crates/horizon-shell-runtime/src/routing.rs:163-179`、`src/terminal/mod.rs:308-323` |

## 拡張の境界で今やり取りできるもの

`crates/horizon-ui/wit/plugin.wit` による。

- 受け取れるもの:
  - ポインタ、ホイール、ドラッグ、キー、IME(変換中と確定)のイベント(178-286 行)
  - 要素の大きさ(117、253-258 行)
  - 文書の選択(134-142 行)
- できること:
  - フォーカスを操作する(84、126-127 行)
  - ポインタを捕捉する(91 行)
  - プロセスを起こし、標準入出力でやり取りする(708-729 行)
- ないもの:
  - 入力欄以外での IME の有効化と、キャレット矩形の指定(`takes_text` はホスト側の `El` だけ、`crates/horizon-ui/src/el.rs:341`)
  - クリップボードへの書き込みと文字列の貼り付け
  - マウスカーソルの形を指定する専用の口(CSS の `cursor` だけ)
  - 自前で描く要素
  - ソケットや共有メモリ

## Blitz の文書が外に求めるもの

文書から外への呼び出しは三つのトレイトに集まる。`ShellProvider`(`packages/blitz-traits/src/shell.rs:11-70`)、`NavigationProvider`(`navigation.rs:10-36`)、`NetProvider` の `NetWaker`(`net.rs:43-45`)。

| 項目 | Blitz での扱い | 出典 |
|---|---|---|
| 入力 | `Document::handle_ui_event(UiEvent)`。ポインタ、ホイール、キー、IME、貼り付け、ドラッグの各型は winit に依存しないただのデータ。serde は付いていない | `packages/blitz-dom/src/document.rs:143-148`、`packages/blitz-traits/src/events.rs:89-108` |
| 座標 | シェルが `page = client + viewport_scroll` を計算して渡す | `packages/blitz-shell/src/window.rs:475-496` |
| ウィンドウのフォーカス | イベントがない。シェルは `Focused` を無視する | `window.rs:816` |
| 当たり判定 | 文書の中(`hit`、`element_from_point`)。シェルは座標を直すだけ | `document.rs:1976-2022` |
| カーソルの形 | 文書がホバーの変化のたびに `set_cursor` を呼ぶ | `document.rs:2546-2548, 2954-3018` |
| IME | フォーカスのときに `set_ime_enabled(true)` と `set_ime_cursor_area` を呼ぶ。矩形は入力欄の内容領域全体で、キャレットではない。呼ぶのはフォーカスのときだけ | `packages/blitz-dom/src/node/node.rs:810-840` |
| 変換中の文字列 | parley のエディタの中に入り、通常の入力欄の描画で描かれる | `packages/blitz-dom/src/events/ime.rs:108-172`、`packages/blitz-paint/src/render.rs:1093-1160` |
| 選択 | 文書が持つ(入力欄の外も) | `packages/blitz-dom/src/selection.rs`、`document.rs:3293-3449` |
| コピーと貼り付け | Ctrl/Cmd+C で `set_clipboard_text`、Ctrl/Cmd+V で `request_clipboard_text` を呼び、返事は `UiEventData::Paste` で戻る | `packages/blitz-dom/src/events/keyboard.rs:40-185` |
| スクロール | 量は要素ごと(`scroll_offset`)と文書全体(`viewport_scroll`)に持つ。描画はそれを変換に焼き込む | `packages/blitz-dom/src/tree.rs:43-62`、`render.rs:260-274, 316-319, 737-743` |
| 描画の切り捨て | 表示範囲とスクロール領域の外にある要素は描かない | `render.rs:534-552, 588-601` |
| スクロール領域の層 | 中身は `push_clip_layer` か `push_layer` で包まれる。ただし層が 1,024 を超えると包まれない。スクロール領域ごとに描く入口はない | `render.rs:726-756`、`packages/blitz-paint/src/layers.rs:6, 63-86`、`packages/blitz-paint/src/lib.rs:48-79` |
| ポップアップ | `<select>` の一覧、日付の選択、`title` の吹き出し、コンテキストメニューはどれも実装がない。外に任せる口もない。外に任せるのはファイル選択だけ(同期) | `packages/blitz-dom/assets/default.css:112-127`、`packages/blitz-dom/src/events/pointer.rs:618-620, 798-815` |
| ナビゲーション | リンクとフォームの送信で `navigate_to`。`target` は読まず、新しいウィンドウの要求はない | `pointer.rs:767-782`、`form.rs:291` |
| 題名 | `<title>` で `set_window_title` | `mutator.rs:1171-1174` |
| フレームの要否 | `is_animating()`、`needs_wakeup_at()`、`request_redraw`、`poll` の Waker | `document.rs:150-162, 2776-2793`、`scrolling.rs:515-517` |
| 時刻 | `resolve_and_settle(now, …)` が埋め込み側の時刻を受ける。スクリプトのエンジンも仮想時刻で動かせる | `document.rs:164-200`、`packages/blitz-vibey-script/src/document.rs:122-160` |
| 窓なしの先例 | `blitz-test-harness` が窓なしで入力を合成し、時刻を進める | `packages/blitz-test-harness/src/harness.rs:125-142` |
| DOM の変更の通知 | `DevtoolsProvider::mutations` が変更をまとめて通知する | `packages/blitz-traits/src/devtools.rs:80-95` |

## 描画命令の記録と直列化

- `anyrender::recording::Scene` はフォントのバイト列と画像のデータを、命令の中に値として持つ(anyrender 0.16.0 `src/recording.rs:147-150, 218-228`)。
- `Paint::Custom` は透明として記録され、`Paint::Resource` は登録済みの ID だけが残る(同 223-225 行)。
- `anyrender_serialize` 0.10.0 は zip にまとめる。中身は `resources.json`、`draw_commands.json`、画像の PNG、フォント。
  - 資源は ID で参照される。
  - シーンごとに資源の収集を作り直すので、シーンをまたいで資源を共有する形はない。差分の形もない。
  - 形式の版は `CURRENT_VERSION = 4`、`MIN_SUPPORTED_VERSION = 2` で、それ以外の安定性の記述はない(`src/lib.rs:91-105, 495-497, 657-661`)。

## Kitesurf の遠隔シーンの扱い

- **入力**: 標準の CDP(`Input.dispatchKeyEvent`、`Input.dispatchMouseEvent`)で、座標はビューポートの画素。当たり判定はエンジン側(`packages/kitesurf-cli/src/playback.rs:803-876`、`packages/engine/src/cdp/input.ts:5-6`)。
- **IME**: `Input.insertText` だけで、`imeSetComposition` は未実装(`input.ts:401-452`)。
- **カーソルの形とクリップボード**: クライアントへ知らせる口は見つからなかった。
- **スクロール**: シーンごとにスクロール量を持つ。差分の矩形は送り手がスクロールを引いたビューポート座標で、クライアントはスクロールの状態を持たない(`packages/engine/src/rbi.ts:18, 27-35, 440-445`)。
- **ダイアログとファイル選択**: 未実装(`packages/engine/src/cdp/page.ts:757, 944`)。
- **資源**: 画像は内容のハッシュで参照する。使うシーンより先に送り、送ったものを文書ごとに記録する(`rbi.ts:16-17`、`scene-stream.ts:100-108`)。

## 未確認

- 窓なしの Blitz 文書を別プロセスで動かし、上の口をプロセス間でつないだものは作っていない。
- 同じ入力から、二つのプロセスの Blitz が同じレイアウトになるか(フォント、時刻、乱数、ネットワークの到着順)は確かめていない。
