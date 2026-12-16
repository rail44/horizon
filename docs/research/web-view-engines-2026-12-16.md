# ペインに実際の Web ページを表示する方式の調査(2026-12-16)

オーナーの問いは「拡張ビューとして Web ブラウザを表示するための選択肢」である。用途は日常の汎用ブラウジングではないが、GitHub 上の PR や diff の確認のような、実ブラウジングに近いものを含む(ログイン状態、JS で動くページ、スクロール、テキスト選択、コメントの入力)。本記録はその選択の材料であり、観察だけを記す。推奨は書かない。

## 調べ方と限界

- 各エンジンのソースを 2026-12-15〜16 時点の HEAD で clone して読んだ。版は crates.io の API で確かめた。それ以外は Web 検索の要約に頼っており、その箇所は「検索」と明記する。
- **何もビルド・実行していないものが大半である。** 実行したのは Blitz main の `screenshot` 例のビルドと描画、`blitz-vibey-script` のテスト、Playwright の Chromium による比較描画だけである。
- **実際の GitHub の PR ページを、どのエンジンでも描画していない。** このセッションのプロキシは `github.com` の HTML と `github.githubassets.com` を拒否した。Servo のビルド済みバイナリを取得して実ページを描かせる実測は、セッションの自動モードの判定で止められた。したがって「GitHub の PR ページが動くか」は、どの候補についても未確認である。
- ログイン状態、日本語 IME の品質、パスキー認証は、どの候補でも実機で確かめていない。
- 読んだ clone は次のとおり。Kitesurf `7c95cf2`、Servo `31f7233`、Blitz `65464e98`、cef-rs `6c4b3df`、CEF `0b90c4d`、WebKit(WPEPlatform のみ)`d74b724`、wry `53c99f5`、Ladybird `ba9abef`、wgpu-scry `6dbf00c`、moli `c533339`。

## Horizon 側の条件

- UI 全体は 1 つのウィンドウの 1 つの Blitz 文書で、vello 0.12 / wgpu 30 で描く。版は blitz-dom 0.3.0-beta.7、stylo 0.25.0、taffy 0.16.1、parley 0.14.0、anyrender 0.16、winit 0.31.0-beta.5、ICU4X 2.4.0(`Cargo.lock`)。
- 拡張の境界は、ホストが持つ文書への DOM 操作である(`docs/extension-boundary-design.md`)。拡張は wasm で、ネットワークは `wasi:http` の `send` をホストが代行し、ホスト名ごとに本人の許可を取る。
- フレームをまたいで残る画素は、カスタムウィジェットが登録する `wgpu::Texture` である。端末がこの経路を使う(`src/terminal/paint.rs` の `Widget for Screen`、`docs/terminal-row-texture-design.md` §2)。パレットやモーダルは同じシーンの上に描かれる。
- IME は Blitz の `BlitzImeEvent::{Preedit, Commit}` として届き、端末は変換中文字列を自分で描いている(`src/terminal/input.rs`)。
- ビューはウィンドウなしで検証する(`AGENTS.md`、`gui-verify`)。
- 独立したプロセスを増やす基準は、更新頻度の差と生存価値の 2 つが揃うことである(`docs/view-runtime-principle.md`)。

## 1. Blitz 本体(上流)

- **版と速度。** crates.io の最新は 0.3.0-beta.7(2026-12-09)。main はその 8 日後で 62 コミット進み、stylo 0.26、taffy は git 参照になっている。直近 6 か月で 918 コミット、うち 805 が Nico Burns である。
- **自己評価。** README は「beta」で、「JS のない有名サイトの多く(Wikipedia、旧 Reddit など)は描ける」とし、「ブラウザの機能すべては目指さない」「webrtc、websockets、localstorage などは提供しない」と書く。ロードマップ(issue #119)では JavaScript 対応は「Backlog」にある。
- **JS の試み。** `blitz-vibey-script` が main にある(Boa 0.22 のフォーク、約 9,500 行、`publish = false`)。作者自身が PR #738 で「vibe coded で通常の水準にない」と書いている。主な用途は WPT ランナーで、ブラウザアプリでは既定で無効の `javascript` 機能である。読み込み時に全スクリプトを一度だけ同期実行する。
  - ある: Node/Element/Document、イベント、タイマー、ES モジュール(同期ローダ)、最小の `fetch`、getComputedStyle、Selection/Range、メモリ内の `history.pushState`(`popstate` は発火しない)。
  - 出現 0 件: XMLHttpRequest、MutationObserver、IntersectionObserver、ResizeObserver、customElements、attachShadow、localStorage、cookie、WebSocket、Worker、matchMedia、FormData、動的 `import()`。
  - 全要素が 1 つのプロトタイプを共有し、`instanceof HTMLInputElement` の類は常に偽である。
- **DOM バインディングに必要な面は blitz-dom にある。** 版付きの `NodeId`、`DocumentMutator`、イベント(祖先の鎖を渡され、順序はハンドラが決める)、計算済みスタイル、CSSOM、矩形の問い合わせ、ヒットテスト、文書レベルのテキスト選択、フォーカス、スクロール(入れ子、連鎖、スムーズ)、`<iframe>` のサブ文書、増分レイアウト、フォーム送信。
- **ソースで確かめた欠落。**
  - コンテナクエリ: `query_container_size` が既定値を返し「事実上無効」(`stylo/dom.rs:711-717`)。
  - shadow DOM: `todo!("Shadow roots not implemented")`(`stylo/dom.rs:96,171`)。
  - `position: sticky`: taffy に渡すだけで、スクロールに追従させるコードが見つからない。
  - `<select>`: 既定スタイルだけで、ドロップダウンの描画がない。
  - `contenteditable`: blitz-dom に 0 件。popover、`::first-letter`、`::first-line` も 0 件。
- **ブラウザアプリ**(`apps/browser`、3,194 行)。タブ、URL バー、履歴、DevTools がある。cookie は reqwest のメモリ内の jar で、永続化のコードはない。
- **WPT。** CI は `css` と `svg` だけを回す。PR #1950 の記述では `css` が 122,643 / 204,850 サブテスト(59.87%)。`dom/` や `html/` の数字は公開されていない。
- **実行した比較。** GitHub の公開 CSS(`@primer/css` 22.3.4)で組んだ自作の diff ページを、Blitz main(JS なし)と Chromium(JS 無効)で 1280 px 幅で描いた。画像は `/tmp/claude-0/s/854032300025/scratchpad/blitz-work/shots/` にある(セッション限り)。
  - 一致: ヘッダ、ラベル、サイドバー、diff の表(色、等幅、行番号、`::before` の記号)、ページの高さ。
  - 相違: `<select>` の選択中の文字が出ない。placeholder が描かれない。`@container` の規則が効かない。`text-overflow: ellipsis` がグリフの途中で切れる。`width:1%` の行番号の列が約 4 倍の幅になる。
  - このページは自作で、GitHub の実ページではない。

## 2. Blitz + JS の先行例: Cloudflare Kitesurf

- **何か。** Cloudflare Workers 上で動く実験的なブラウザエンジン。エージェント向けで、CDP を話す。自己評価は「概念実証で、多くの部分が未完成」(`AGENTS.md`)。Apache-2.0。11 月 12 日以降の 4 週間で 14 タグ。
- **版は Horizon と同一。** blitz-dom/html/paint/traits 0.3.0-beta.7、stylo 0.25.0、selectors 0.43.0、taffy 0.16.1、parley 0.14.0、anyrender 0.16.0。描画は vello_cpu 0.5 で、GPU の経路はない。
- **素の Blitz ではない。** レジストリの tarball に当てるパッチ群を持つ。

  | 対象 | 本数 | 追加 / 削除行 | 主な内容 |
  | --- | --- | --- | --- |
  | blitz-dom | 165 | +33,316 / −6,925 | shadow DOM とスロット、選択とキャレット、テキスト入力の埋め込み側制御、コンテナクエリ、`:has()` の無効化、CSS 2.1 の表、カウンタ、bidi、quirks モード、srcset、遅延 `@font-face`、ノード格納の圧縮 |
  | blitz-paint | 55 | +4,774 / −1,060 | 装飾、表の境界、backdrop-filter、縦書き、ヒットテスト用の印 |
  | stylo | 45 | +2,676 / −514 | gecko 限定の機能を servo ビルドで有効化、スタイルキャッシュ |
  | taffy | 26 | +3,286 / −892 | フロート、グリッド、表の幅 |
  | parley / parley_engine | 21 | +5,561 / −653 | インラインの装飾、`dir=auto`、行の切り詰め |
  | boa_engine ほか | 49 | +5,238 / −1,245 | 埋め込み用プロキシ、バイトコードの退避 |

  行数で最大なのはノード格納の圧縮で、Workers のメモリ上限のためのものである。`scripts/patches/README.md` は上流への還元について「する」と書き、beta.7 がすでに 3 系列を取り込んだと記す。
- **JS。** ページのスクリプトは基本的に workerd の V8 isolate で動く。workerd は文字列からのコード生成を禁じるので、エンジンがスクリプトを先に取得して束ね、`eval` や後から挿入されたスクリプトは wasm 内の Boa 0.22 で動かす。Boa と V8 の橋は `js_sys` で書かれ、wasm32 専用である(4,401 行)。
- **DOM と Web API は自作の TypeScript。** `dom-shim` が 59,320 行(199 クラス)、タイマー・fetch・XHR・ストレージ・オブザーバ・カスタム要素などを持つ `page-script` が 33,957 行。jsdom などからの派生ではない。`page-script` が workerd に結び付いている(Worker Loader、JSRPC、外向き通信の関門)。
  - ある: イベント一式、fetch、非同期 XHR、cookie(エンジン側の jar)、localStorage、メモリ内 IndexedDB、History、フォーム、Selection/Range、contenteditable、MutationObserver、IntersectionObserver、カスタム要素、shadow DOM、canvas 2D、Web フォント、WebSocket。
  - ない、または範囲外: サービスワーカー、同期 XHR、Navigation API、View Transitions、WebGL、生きた SVG DOM、親 isolate での iframe の JS、`navigator.clipboard`。`alert` は何もしない。
- **ネイティブへの組み込み例はない。** Rust の中核はホストでテストされる(`#[test]` が 1,544)が、Boa の統合と JS との境界は wasm 専用で、公開面は wasm-bindgen である。唯一のネイティブのバイナリは端末クライアントで、エンジンには CDP で遠隔接続し、ラスタライザの wasm を wasmtime 36 で動かす。
- **描画の受け渡し。** 独自のバイト形式「KSC0」にシーンを記録し、別の isolate が再生する。記録側は `anyrender::PaintScene` の実装で、再生側は任意の `PaintScene` に対して総称的である(`scene_replay.rs:1430`)。「デコーダと同じ版でしか使えず、安定した公開形式ではない」とある。差分フレームと、最大 60 fps のシーンのストリームがある。
- **対話操作。** マウス、キー、ホイール、`insertText`、ヒットテスト、`:hover`、キャレット、ドラッグ選択、テキスト編集、入れ子スクロールはある。`imeSetComposition`、タッチ、ドラッグは空の応答を返すだけである。クリップボードの貼り付けの経路は見つからなかった。
- **互換性の証拠。**
  - WPT は 12,863 ファイルを選んで登録しており、明示の期待値は PASS 8,458、FAIL 1,986、TIMEOUT 287。`dom` は 522 中 PASS 389、`editing` は 142 中 46、`custom-elements` は 40 中 17、`input-events` は 9 中 0。
  - Playwright 自身のテストは 591 件を固定し、FAIL 302、SKIP 261、PASS 28(記載のないものは PASS 扱い)。
  - 実サイトの fixture はない。`dom-shim` に GitHub の Turbo や `behaviors.js` に合わせた注釈が 3 箇所あり、GitHub のページが試された形跡はある。PR ページやログイン状態についての試験や記述はない。
- **状態の永続化はない。** cookie と localStorage は接続ごとのメモリ上にあり、ホストが保存先を渡す口はある。

## 3. Servo の埋め込み

- **版。** crates.io の `servo` は 0.9.0(2026-12-10、MSRV 1.88)。4 月の 0.1.0 以降ほぼ月次で、月次リリースは破壊的変更を含む版番号である。半年ごとの LTS があり、約 9 か月のセキュリティ修正が付く(検索)。
- **埋め込み API**(`components/servo`)。`ServoBuilder`、`WebViewBuilder`、`WebView`、`WebViewDelegate`。ハンドルは `Rc` で単一スレッドである。デリゲートは、ナビゲーションの許可、新しいウィンドウ、権限、HTTP 認証、カーソル、フレームの準備完了、クラッシュの通知、リソースの横取りを持つ。`<select>`、ファイル選択、IME、ダイアログ、コンテキストメニューは `EmbedderControl` として埋め込み側に渡される。**ダウンロードのデリゲートはない。**
- **描画は GL が必須。** WebRender 0.70.1 に wgpu や Vulkan の依存はない。`RenderingContext` の実装は、ウィンドウ、親の GL コンテキスト内の FBO、ソフトウェア(「一般に性能が悪い」と文書にある)の 3 つ。Servo 自身は dmabuf や Vulkan への書き出しを持たない。
- **wgpu のテクスチャへ渡す経路は埋め込み側のコードにある。**
  - Slint の例(Servo 0.7.0): Vulkan の外部メモリ(`OPAQUE_FD`)で作った画像を GL に取り込み、`glBlitFramebuffer` で写して `texture_from_raw` で包む。CPU コピーはなく、フレームごとに GPU ブリット 1 回。呼ぶたびに VkImage を作り直している。wgpu が Vulkan バックエンドであることが前提。
  - `grafting`(wgpu-graft、Servo 0.9.0、wgpu 28〜31): 同じ方式の部品化。`demo-servo-blitz` は anyrender_vello + vello 0.11 + wgpu 30.0.2 の上で `try_register_custom_resource` に取り込んだテクスチャを登録しており、Horizon の端末と同じ経路である。README は IME について「確定のみで、変換中表示と選択は出していない」と書く。実機の確認記録は Servo 0.7.0 のものである。
  - iced_servo、iced_webview_v2、servo-gtk はソフトウェア描画と CPU 読み出しである。
- **入力。** `InputEvent` にマウス、ホイール、キー、タッチ、IME(`Update`=変換中、`Commit`、`DeleteSurrounding`、`Dismissed`)、編集操作(コピー、切り取り、貼り付け)がある。
  - IME の候補位置は `<input>` 要素の矩形で、キャレットの矩形ではない。
  - contenteditable での変換は未対応(`editing.rs:396,439` の TODO)で、その経路全体が既定で無効の設定の下にある。
  - `CompositionEvent` は既定で無効。
  - 選択を埋め込み側から取得・設定する API はなく、その issue(#50640〜#50642)は 2026-12-08 に立った。
  - クリップボードはテキストのみ。ドラッグ&ドロップは未実装(#7529、2015 年から)。
- **プロセス。** 既定は単一プロセスで、サンドボックスも無効。マルチプロセスにすると、埋め込み側の実行ファイル自身が `--content-process` で再実行される。描画とネットワークは埋め込み側のプロセスに残る。**Servo 全体を別プロセスに置いてフレームを返す形は `components/servo` にない。** Verso / tauri-runtime-verso はエンジンを別プロセスにするが、そのプロセスが自分のウィンドウを持ち、フレームは返さない(Verso は保守終了)。
- **状態。** `Opts.storage_directory` に cookie、認証、HSTS を置くが、書き込みは正常終了時だけである。localStorage は SQLite。IndexedDB とサービスワーカーは既定で無効。**WebAuthn はない**(#37148)。プロキシは環境変数を読む。
- **Horizon と同じ依存グラフに入るか。** マニフェストとレジストリの情報からの導出で、`cargo` での解決は試していない。
  - **ICU4X が交わらない。** `servo-script` 0.9.0 → `mozjs =0.28.0`(`intl`)→ `mozjs_sys` 153.8.0-0 → `icu_capi =2.1.2` → `icu_properties ~2.1.1`。Horizon の `parley_data` 0.14.0 は `icu_properties 2.4.0` を要求し、ロックは 2.4.0 である。同じメジャーなので Cargo は 2 つ持てず、範囲が交わらない。この連鎖は crates.io の API と Horizon のレジストリで確かめた。Slint の例が同じ理由で Slint を parley 0.12 より前に固定している。
  - **stylo は 1 つしか置けない**(`links = "servo_style_crate"`)。`servo` 0.9.0 は `^0.25.0` で Horizon と一致するが、stylo は 11-02 から 12-14 の間に 0.23、0.24、0.25、0.26 が出ており、Blitz main と Servo main はすでに 0.26 にいる。共有した場合、設定やスレッドプールなどプロセス全体の状態も共有になる。実行時の影響は未確認。
  - freetype、fontconfig、sqlite、jemalloc、SpiderMonkey(静的な C++ ライブラリ、既定ではビルド済みを取得)が加わる。
- **互換性。** WPT のスコアは 2025 年末で 61.6%(検索)。ランナーは実験的な設定を有効にして測っている。
  - 既定で無効: IntersectionObserver、コンテナクエリ、`execCommand`/contenteditable の編集、非同期クリップボード、`FontFace` API、adoptedStyleSheets、Web Animations。
  - 未実装: View Transitions、Navigation API。
  - 既定で有効: カスタム要素、shadow DOM、ES モジュールと import map、ResizeObserver、MutationObserver、`<dialog>`、popover、sticky、グリッド。
  - 2026 年の月次報告の要約に、github.com が動くという記述は見つからなかった。github.com を題に含む issue は、2016 年からの #9914 が開いたまま、2025〜2026 年のクラッシュや読み込みの不具合 3 件が閉じている。

## 4. CEF のオフスクリーン描画

- **バインディング。** tauri-apps/cef-rs 158.1.1(2026-12-12、Chromium 158.0.8127.108)。週に数回の点リリースがある。ビルド時に CEF の配布物を取得し、CMake と Ninja でラッパを組む。`examples/osr` は wgpu 30 と winit 0.30 の例で、入力は一切扱っていない。
- **フレーム。** `OnPaint` は BGRA のバッファと変更矩形。`OnAcceleratedPaint` は Linux では dmabuf のプレーンを渡すが、バッファはプールのもので「コールバックの外で触れてはならず、自分のテクスチャに写せ」という契約である。cef-rs の取り込みコード(`accelerated_osr`)は ash で VkImage を作って `texture_from_raw` で包み、自分のテクスチャへ写して提出の完了を待つ。**GPU 上に留まるが、フレームごとに GPU コピー 1 回と同期待ちがある。** ホストと CEF が同じ GPU・ドライバであることが条件。
  - `--use-angle=gl-egl` が要る。OBS は NVIDIA ではハードウェアアクセラレーションを切っている。
  - 上流の cefclient は X11 でも Wayland でも OSR を動かす。cef-rs の例は X11 を強制している。
  - bevy_cef は Linux では CPU の `on_paint` を使っている。
- **入力と IME。** `Send*Event`、`ImeSetComposition`、`ImeCommitText`、文字ごとの矩形を返す `OnImeCompositionRangeChanged`(候補ウィンドウの位置に使える)。上流の Linux のサンプルは IME を実装しておらず、bevy_cef が winit の IME を繋いでいる。`<select>` は `PET_POPUP` として画素が届き、ホストが合成する。
- **プロセスとサンドボックス。** Chromium のマルチプロセス。補助の実行ファイルが要る。Linux のサンドボックスはユーザー名前空間か setuid の `chrome-sandbox` が要り、Ubuntu 24.04 の AppArmor の制限に当たる(検索)。bevy_cef は Linux では既定で切っている。メッセージループは外部ポンプで winit から回せる。
- **状態。** `root_cache_path` と `persist_session_cookies` で永続化できる。オフスクリーンのブラウザで WebAuthn の画面が出るかは未確認。
- **大きさと更新。** 配布物の大きさは CDN が拒否されて測れなかった。Arch のパッケージで 149 系が約 110 MB(展開後 354 MB)(検索)。CEF は約 4 週ごとに新しいブランチを切り、安定版への修正は約 2 週間である。BSD ライセンス。

## 5. WPE WebKit のオフスクリーン描画

- **API。** 新しい WPEPlatform は 2.56 から WPE WebKit に常に含まれる。埋め込み側は `WPEDisplay`、`WPEToplevel`、`WPEView` を継承する。フレームは `render_buffer(view, buffer, damage_rects)` に `WPEBufferDMABuf` か SHM として届き、埋め込み側が `buffer_rendered` と `buffer_released` を呼ぶ。**解放を埋め込み側が決める契約なので、写さずに持ち続けられる。** ウィンドウなしの `WPEDisplayHeadless` が同梱されている。
- **入力と IME。** `WPEEvent` を作って `wpe_view_event` に渡す。IME は `WPEInputMethodContext` を継承し、変換中文字列、カーソルの領域、周辺テキストを扱う。クリップボードとアクセシビリティの型もある。
- **Rust。** `wpe-webkit` と `wpe-platform` 2.54.3(2026-11-27、gir 生成、ダウンロード各約 170)。継承用の trait がある。
- **wgpu への取り込みの実例。** `scrying` 0.8.1 と `grafting` 0.7.0 が、ヘッドレスの WPE から dmabuf を wgpu の Vulkan に取り込む。AMD RADV で画素まで確認とある。この包みの制限として、固定の描画サイズ、永続しないネットワークセッション、クラッシュからの復帰なし、ドラッグ&ドロップなし、Wayland のセッションが要ること、が文書にある。
- **配布。** Ubuntu 24.04 と 26.04 にバイナリパッケージがない(パッケージ索引で確認)。Debian にはソースパッケージがあり、Fedora は COPR である。同梱する場合のビルド時間と大きさは未確認。
- **WebAuthn。** WebKit の bug 205350 が開いたままである(検索)。
- **WebKitGTK。** Ubuntu に 2.52.6 がある。画面外のテクスチャに描く API は見つからず、スナップショットだけである。

## 6. その他

- **ネイティブの子サーフェス(wry)。** wry 0.58.2 の `build_as_child` は X11 のハンドルしか受け付けず、Wayland では GTK のコンテナに入れる形だけである(`src/webkitgtk/mod.rs:150-153`)。CEF も Wayland では親ウィンドウを持てない。子サーフェスはホストのシーンの上に合成されるので、パレットやモーダルをその上に描けない。
- **ヘッドレス Chromium と CDP。** `Page.startScreencast` は base64 の JPEG か PNG を WebSocket で送り、GPU のハンドルも変更矩形もない。カーソル形状のイベントと、変換中文字の矩形を返す API は見つからなかった。
- **Ladybird。** 2026-11-23 に最初のアルファ(検索)。JS は JIT なし。UI は Qt だけで、埋め込み用の C API や文書はない。
- **Gecko。** デスクトップの埋め込み API は見つからなかった。
- **Ultralight。** 公開リポジトリの最終コミットは 2023-07-21。中核はプロプライエタリ。
- **moli。** Blitz の上ではなく自前の DOM・レイアウトと V8 を持つヘッドレス専用のブラウザで、ウィンドウの経路がない。
- **webatom。** blitz-shell と QuickJS を別スレッドで繋ぐ試み。1 コミットのみ。

## 候補の対照

| | Blitz + JS(上流の vibey-script) | Blitz + JS(Kitesurf の資産) | Servo 埋め込み | CEF OSR | WPE WebKit |
| --- | --- | --- | --- | --- | --- |
| エンジンの成熟 | 作者が「通常の水準にない」と書く | 「概念実証」 | 月次リリース、LTS あり | Chromium 158 | WebKit 2.54 |
| Horizon の描画系との関係 | 同じ文書モデルと描画系 | 版は同一。パッチ 300 本超の上に成り立つ | 別物。GL のフレームを Vulkan に渡す | 別物。dmabuf を Vulkan に取り込む | 別物。dmabuf を Vulkan に取り込む |
| フレームの渡し方 | シーンのまま描ける | `PaintScene` に再生できる | GPU ブリット 1 回(埋め込み側のコード) | GPU コピー 1 回と同期待ち | 写さずに持てる契約 |
| 同じバイナリに入るか | 入る | 中核は入りうるが JS との橋は wasm 専用 | ICU の範囲が交わらない。stylo は共有 | 動的リンク。補助プロセスが要る | システムのライブラリに動的リンク |
| 変換中の IME | Blitz に composition イベントが入った(main) | 空の応答 | `<input>`/`<textarea>` はある。contenteditable は未対応 | API あり。Linux の上流サンプルなし | API あり |
| ログインの永続化 | cookie の永続化なし | なし(保存先を渡す口はある) | 正常終了時に保存 | あり | API にはある。scrying の包みは非永続 |
| パスキー | なし | なし | なし | 未確認 | 未対応 |
| 配布 | クレート | クレートとパッチ、TS 9.3 万行 | クレートと SpiderMonkey | 展開後 約 350 MB を同梱 | Ubuntu にパッケージなし |
| GitHub の PR ページ | 未確認 | 未確認(試された形跡のみ) | 未確認 | 未確認(エンジンは Chromium) | 未確認(エンジンは WebKit) |

## 確かめられなかったこと

- どの候補でも、実際の GitHub の PR ページと「Files changed」が動くか。ログインした状態ではどうか。
- GitHub の diff がサーバーの HTML に入っているか。間接的な取得では、小さな PR では diff の行が含まれ、ロックファイルだけの PR では含まれなかった。行数や埋め込みデータは見ていない。
- Servo: 0.9.0 と Horizon を 1 つのグラフで `cargo` が解決するか。stylo を共有したときの実行時の挙動。別プロセスに置いて dmabuf を返す構成の実例。ビルド時間と大きさ。
- Kitesurf: パッチ群が当たった中核がネイティブでビルドできるか(ビルドしていない)。`dom-shim` を workerd 以外の JS エンジンに載せた例。
- CEF: 配布物の大きさ。Wayland のネイティブなセッションでの OSR。オフスクリーンでの WebAuthn。日本語 IME の品質。
- WPE: 同梱する場合のビルド時間と大きさ。サンドボックスの要件。日本語 IME の品質。
- どの候補でも、スクロール時の遅延と負荷。
