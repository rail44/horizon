# Web ビューのエンジン: CEF、Servo、WPE WebKit のスパイク(2026-12-16)

`web-view-engines-2026-12-16.md` の続き。三つのエンジンをそれぞれ
オフスクリーンで組み込み、同じ実ページを描かせた観察の記録。評価と
選択はここに書かない。

## 方法

- コードは `spikes/web-view/{cef,servo,wpe}`(それぞれ独立のワーク
  スペース)と、三つが共通で評価する `spikes/web-view/probe.js`。
  今のツリーからは消してあり、`c9ddddf6` にある。
- 題材は `https://github.com/rail44/horizon/pull/64/files`(公開 PR の
  「Files changed」、86 ファイル、+4,230 −737)。ログインしていない。
- 各スパイクは 1280×900 のビューを作り、読み込み完了を待ち、フレームを
  PNG に保存し、`probe.js` をページで評価し、ホイール(1 回 120 px)を
  30 回送って「送ってから次のフレームが届くまで」を測り、プロセス群の
  常駐メモリを読む。
- 環境は Ubuntu 24.04 のコンテナ、4 コア、15 GB、**GPU なし**
  (`/dev/dri` がない)、ディスプレイなし。三つともソフトウェア描画で、
  フレームは CPU のメモリ経由で受け取った。

## 測れなかったこと

- GPU 経由の受け渡し(dmabuf や共有テクスチャから wgpu へ)。GPU がない。
- 文字入力、IME の変換中表示、選択とクリップボード。未着手。
- ログイン状態と、再起動をまたぐ cookie の永続。プロファイルの
  ディレクトリは渡しているが、ログインしていない。
- Horizon のペインへの組み込み。スパイクは単独の実行ファイルである。

## 結果

時間は他のビルドが止まった状態での 1 回の実行。

| | CEF 158.1.1 (Chromium 158) | Servo 0.9.0 | WPE WebKit 2.54.5 |
|---|---|---|---|
| 受け取り方 | `OnPaint`(BGRA) | `SoftwareRenderingContext` を `read_to_image` | `WPEView::buffer-rendered`(SHM) |
| 読み込み完了 | 4.3 秒 | 4.8 秒 | 1.4〜3.2 秒(2 回目以降はキャッシュあり) |
| ホイール→フレーム 中央値 | 16.6 ms | 119.5 ms | 16.7 ms |
| 同 p90 | 19.7 ms | 370.3 ms | 31.2 ms |
| 同 最大 | 34.7 ms | 636.6 ms | 49.2 ms |
| 2 秒以内に届いた回数 | 30/30 | 26/30 | 30/30 |
| 常駐メモリ(全プロセス) | 840→1,024 MiB | 932→1,019 MiB(単一プロセス) | 765→836 MiB |
| 主な共有ライブラリ | `libcef.so` 285 MB(strip 後) | 実行ファイル 156 MB | `libWPEWebKit-2.0.so` 165 MB |
| ビルド | 約 6 分(配布物 340 MB の取得を含む) | 約 26 分 | 約 2 時間(ソースから、他のビルドと競合) |

- diff のセル数(`probe.js` の `diffCells`)は評価の時点で変わる。ページは
  静かになったあとで残りの diff を取りに行く。全部が入った状態は 4,532
  セル、51,800 要素、高さ約 100,000 px で、Servo と WPE で同じ値を見た。
  CEF は評価が早い回で 146、遅い回で 2,572 だった。
- Servo の数字は、全 diff が入った状態で測っている。

### CEF

- 描画は Chromium そのもので、以後の比較の基準にした。
- `probe.js` の機能はすべてある(`PublicKeyCredential` を含む)。
- `--no-sandbox`、`--disable-gpu`、`--no-zygote`、
  `--ozone-platform=headless` を付けて動かした。
- 実行には `libcef.so` とリソース一式を実行ファイルの隣に置く。

### Servo

- **既定の設定では diff が読み込まれない。** コンソールに
  `IntersectionObserver is not defined` が出て、146 セルで止まる。
- servoshell の「実験的」設定群(`dom_intersection_observer_enabled`
  ほか 18 個)を有効にすると全 diff が入り、コンソールのエラーは 0 件。
- その状態でも `probe.js` が「ない」と答えるもの:
  `adoptedStyleSheets`、`startViewTransition`、`navigation`、
  `serviceWorker`、`credentials`、`PublicKeyCredential`、
  `CSS.supports("selector(:has(a))")`、subgrid。
- レイアウト、ファイルツリー、diff の色分け、行番号は Chromium と一致
  して見える。見える違いは二つ。
  - **octicon の色が抜けて黒になる。** `getComputedStyle` の `color` と
    `fill` は CEF と同じ値(フォルダ `rgb(84, 174, 255)`、変更印
    `rgb(154, 103, 0)`)を返す。Servo はインライン SVG を XML に直列化
    して resvg で画像にする(`components/layout/replaced.rs`、
    `components/net/image_cache.rs`)。色が落ちる箇所は特定していない。
  - **diff の `+` `-` が本文の先頭に重なる。** 記号は
    `.blob-code-marker::before`(`position: absolute`)で、計算済みの
    `left` は CEF が `8px`、Servo が `30px`。セルの
    `padding-left: 22px` の分だけ違う。
- CEF は同じコンテナ、同じフォント、同じソフトウェア描画でどちらも
  正しく描いた。

### WPE WebKit

- Ubuntu にパッケージがなく、公式のソース(`wpewebkit-2.54.5.tar.xz`)
  からビルドした。有効にしたのは WPEPlatform とそのヘッドレス版だけで、
  動画、音声、WebRTC、DRM と Wayland のプラットフォームは切った。
- `ENABLE_VIDEO=OFF` で `USE_GSTREAMER` が既定の ON のままだと
  コンパイルが通らない。この組み合わせは上流で試されていないと見える。
  今回は GStreamer のヘッダの場所を `CPATH` で補い、次の 5 ファイルの
  `USE(GSTREAMER)` の分岐に `ENABLE(VIDEO)` を足して通した。
  `-DUSE_GSTREAMER=OFF` で最初から構成する方法は試していない。
  - `Source/WebCore/platform/VideoDecoder.cpp`
  - `Source/WebCore/platform/mediacapabilities/PlatformMediaEngineConfigurationFactory.cpp`
  - `Source/WebKit/GPUProcess/media/gstreamer/RemoteMediaPlayerProxyGStreamer.cpp`
  - `Source/WebKit/WebProcess/glib/WebProcessGLib.cpp`、
    `Source/WebKit/UIProcess/glib/WebProcessPoolGLib.cpp`、
    `Source/WebKit/WebProcess/wpe/WebProcessMainWPE.cpp`(呼び出し側)
- Rust 側は crates.io の `wpe-webkit` / `wpe-platform` 2.54.3 で、
  スパイクは書いたままの形でコンパイルが通った。
  `wpe_display_headless_new` だけはバインディングになく、`extern "C"`
  で宣言した。
- 描画は CEF と見分けがつかない。アイコンの色も diff の記号の位置も
  正しい。
- `probe.js` で「ない」のは `credentials` と `PublicKeyCredential` だけ。
- フレームは `buffer-rendered` で SHM のバッファとして届き、
  `import_to_pixels` は 0.01 ms だった。
- **スクロール直後のフレームは、diff の列がまだ描かれていないことが
  ある。** 30 回送った 0.8 秒後に取ったフレームでは列が空白で、8 秒後
  には描かれていた。上の「ホイール→フレーム」は中身が揃ったフレーム
  までの時間ではない。CEF と Servo で同じ確認はしていない。

## 環境に加えた変更

- 環境 `horizon` のネットワーク許可に `cef-builds.spotifycdn.com`、
  `github.githubassets.com`、`wpewebkit.org` を足した。
- コンテナに WPE のビルド依存(GLib、libsoup3、HarfBuzz、ICU、libepoxy
  などの開発パッケージ)を apt で入れた。
- ビルド物はセッションのスクラッチ領域にあり、リポジトリには
  スパイクのソースだけがある。
