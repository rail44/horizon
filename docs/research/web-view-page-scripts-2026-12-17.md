# Blitz の文書でページの JS を動かす方法の調査(2026-12-17)

観察の記録。判断は含めない。
前提は `docs/research/web-view-prototype-2026-12-17.md`(試作)と `docs/research/web-view-blitz-spike-2026-12-16.md`(上流の `blitz-vibey-script` で GitHub がどこで止まるか)。
題材はどれも `https://github.com/rail44/horizon/pull/64/files`、ログインなし。

## JS の仕事は二つに分かれる

- **エンジン**: 言語を実行する部分。V8、QuickJS、Boa など、クレートとしてそのまま使えるものがある。
- **Web API**: ページの JS が呼ぶ `document.querySelector`、`MutationObserver`、`fetch` など。エンジンには入っておらず、ブラウザの側が文書につないで用意する。Blitz が持つのは文書とスタイルと配置までで、ここは上流の試験的な `blitz-vibey-script` にだけある。

## ページが使う API の量

Chromium 159(headless)で、Web API の関数とプロパティに数える細工をしてからページを開き、差分が全部出るまでに触れたものを数えた。

- 347 個(93 インターフェース)。計測用のもの(`Performance*` など)や IndexedDB も含む。なくても動くものがどれだけあるかは調べていない。
- 差分は 146 → 2,572 → 4,532 セルと増え、最後の要素数は約 52,000 になった。

この 347 個の名前が、各実装のソースに一度でも出てくるかを数えた。名前があるだけで、正しく動くかは分からない。上限の目安である。

| 実装 | DOM とレイアウト | JS エンジン | 名前がある数 |
|---|---|---|---|
| `blitz-vibey-script`(上流 `65464e98`) | Blitz | Boa | 169 / 347 |
| `tinybrowser-dev/tinybrowser`(`5d9fc3d`) | Blitz のフォーク | QuickJS-ng | 311 / 347 |
| `project-oxi/oxibrowser`(`2c99c75`) | 自前の DOM、描画に Blitz | Boa | 183 / 347 |
| `gterzian/formal-web`(`e116882d5`) | Blitz のフォーク | V8 か Boa | 123 / 347 |
| `h4ckf0r0day/obscura`(`093cfae`) | 自前 | V8 | 291 / 347 |
| `JohannaWeb/Aurora`(`9481925`) | 自前の DOM を Blitz の文書に写す | V8 | 246 / 347 |

- `blitz-vibey-script` にないもの: `customElements`、`MutationObserver`、`IntersectionObserver`、`AbortController`、`FormData`、`cookie`、`attachShadow` など。GitHub の画面を組み立てる部品はカスタム要素である。
- どの実装も、この PR ページで実際に動くかは確かめていない。

## 描画命令を外から取り出せるか

anyrender の命令の列を、改造なしで受け取れるかをソースで見た。

| 実装 | 命令を出すか | 取り出し口 |
|---|---|---|
| 上流の Blitz(`blitz-vibey-script` を含む) | 出す | `ScriptDocument` は `BaseDocument` を持ち、公開の `paint_scene` に渡せる |
| `tinybrowser` | 出す | ない。`renderer` の公開関数は画像を返し、描画先は `TinySkiaScenePainter` に固定 |
| `formal-web` | 出し、別プロセスへ送る | 内部のプロセス間通信だけ(`publish = false`) |
| `Aurora` | 出す | 描画先を渡せる関数は非公開のモジュールの中 |
| `oxibrowser` | 出す | PNG にする非公開の関数の中で使い切る |
| `obscura` | 出さない(`tiny-skia` に直接描く) | ない |

## `blitz-vibey-script` と同じ仕事をする部品

Blitz の文書に対して JS を実行し、DOM の API、イベント、タイマーをつなぐ部品を、GitHub のコード検索、crates.io で `blitz-dom` に依存するクレート、上流の一覧(`DioxusLabs/blitz` #613)から探した。ソースを読んだだけで、動かしていない。

| 部品 | JS エンジン | 名前がある数 | 分かったこと |
|---|---|---|---|
| `Chomeles/sharko-browser` の `crates/script` | V8 | 326 / 347 | `BaseDocument` を呼び出し側が持ち、`&mut` で渡す独立したクレート。`customElements`、`MutationObserver`、import map もある。ライセンスは PolyForm Strict(非商用、再配布と改変は不可)。手元に複製した `blitz-dom` と `blitz-paint` に改造の印が 247 か所ある |
| `krazyjakee/blitsen` | QuickJS / Bun | 224 / 347 | 自作アプリ用で、任意のサイトは対象外と書いてある。`customElements` なし |
| `ps-blitz-script`(crates.io) | 自作のインタプリタ | 158 / 347 | Pathscale の Blitz のフォーク専用。import map に未対応 |
| `hpx-browser`(crates.io) | V8(`deno_core`) | 132 / 347 | 上流の `blitz-dom` を使う。UI イベントを文書に渡す処理が見当たらない。`customElements` なし |
| `kiln-app`(crates.io) | QuickJS | 124 / 347 | アプリを動かすプログラムで、ライブラリの口がない |

## `tinybrowser`

Blitz の上に JS と Web API を載せた実装のうち、一番広く揃っていた。

- MIT。2026-08-21 に始まり、2026-12-16 まで更新がある。自己評価は「experimental」。
- WPT の表示(2026-12-15、`5d9fc3df`)では、サブテストの 70.8 %(1,599,491 / 2,259,203)が通る。`shadow-dom` 61.5 %、`intersection-observer` 55.3 %、`custom-elements` 17.7 %、`input-events` 5.5 %。
- Blitz のフォークは上流の 2026-12-04 から分かれ、158 コミット先行、90 コミット遅れ。
- QuickJS-ng は JIT を持たない。README は「JS の重いページは V8 より遅い」と書く。
- 描画は一回ごとの画像を返す作りで、「headless, one-shot screenshots only」とある。内部では `blitz_paint` から `anyrender::Scene` を作っている箇所がある(`crates/renderer/src/engine/paint.rs`)ので、命令の列を取り出せる見込みはある(推測)。
- 入力は CDP の `Input.*` で受ける。IME の変換中の文字列を受ける口は見つからなかった。
- ビルドして PR ページを開くところまではしていない。

## `formal-web`

- MIT。README は「macOS でしか動かしていない」と書く。
- プロセスの分け方が今の試作と同じである。文書を持つ content プロセスが、anyrender の描画命令を直列化して graphics プロセスに送る。
- その形は、anyrender の型をそのまま使わず、全フィールドを書き出した自前の型にしている(`ipc_messages/src/content.rs` の `SerializableRenderCommand`)。理由として、「anyrender の型は既定値のフィールドを省くことがあり、自己記述の形式なら読み戻せるが、postcard では読めない」と書いてある。

## 送る形が MessagePack である理由

- 計測用の試作で選んだものが残っている。ほかの形式との比較はしていない。
- anyrender の型を serde でそのまま送るには、フィールド名を一緒に書く形式が要る(上の `formal-web` の説明と同じ理由)。MessagePack はその一つで、バイト列も短く書ける。
- Horizon のほかのプロセス間の通信は、`crates/horizon-wire` の `WireCodec`(`remoc::codec::Postbag`)にそろえてある。命令の型を自前で定義すれば、上の制約はなくなる。

## JS なしで差分を最後まで出せるか

- 差分の続きは、`<include-fragment src="…">` というカスタム要素の中身として届く。GitHub の JS がしているのは、`src` の HTML を取って要素と置き換えることである。
- `curl` に `Accept: text/html` を付けて同じ URL を取ると、HTML が返った。1 回目が 2,426 セル、2 回目が 1,960 セルで、最初の 146 と足して 4,532 になり、Chromium の数と一致した。
- JS なしでは、これを補っても、メニュー、ファイルの絞り込み、コメントの入力、表示済みの印などは動かない。

## 大きなページの速さ

差分を全部つないだページ(5.4 MB、約 52,000 要素)を、試作の `horizon-web-engine` に読ませた。

| | そのまま | `lang` を外したもの |
|---|---|---|
| 最初のレイアウト(スタイルから配置まで) | 16 秒 | 0.66 秒 |
| うち文字の整形 | 16 秒 | 0.27 秒 |
| うちスタイル / 配置 | 0.19 / 0.14 秒 | 0.18 / 0.13 秒 |

- 遅いのは文字の整形で、`fontique` 0.14.0 が、文字のまとまりごとに fontconfig の `FcFontMatch` を呼んでいた。
- `fontique` は、代わりのフォントの検索結果を「文字の種類と言語」の組で覚える。覚える対象の表にない組は、結果を捨てて毎回検索し直す(`src/fallback.rs` の `canonical_locale`、`src/collection/mod.rs` の `fallback_families`)。ページの `<html lang="en">` がこれに当たった。
- 最初の 146 セルのページでも、整形は 0.97 秒から 0.013 秒に減る。
- 上流には近い内容の報告がある(`linebender/parley` #899)。ただし「Linux では起きない」と書かれていて、この場合は含まれていない。
- 機械が混んでいるときは、同じページに 33〜52 秒かかった。
- macOS では fontconfig を使わないので、同じことが起きるかは分からない。

`lang` を外したページを Horizon に映し、ホイールから新しい絵がホストに届くまでを測った(60 回、中央値 / p90)。1x で 16.5 / 18.2 ms、2x で 17.1 / 18.7 ms だった。最初の 146 セルのページでは 3〜6.5 ms である。

## 確かめていないこと

- `tinybrowser` で GitHub の PR ページが動くか。動いたときの速さとメモリ。
- ログインした状態のページ。ログインに要る cookie の保存は、試作にはない。
- 347 個の API のうち、差分の表示とレビューの操作に本当に要るもの。
- V8 か QuickJS を `blitz-dom` に直接つないだときの、手間と速さ。
