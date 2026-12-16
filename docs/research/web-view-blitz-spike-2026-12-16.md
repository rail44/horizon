# Web ビューのエンジン: Blitz 本体のスパイク(2026-12-16)

`web-view-spikes-2026-12-16.md`(CEF、Servo、WPE WebKit)と同じページを、
Blitz の main ブランチで描かせた観察の記録。評価と選択はここに
書かない。

## 方法

- コードは `spikes/web-view/blitz`(独立のワークスペース)。Blitz は
  main の `65464e98`(2026-12-16)を git で参照する。スクリプト
  エンジンの `blitz-vibey-script` は `publish = false` で crates.io に
  ない。
- 題材は同じ `https://github.com/rail44/horizon/pull/64/files`、
  1280×900、倍率 1、ログインなし。
- 三通りで走らせた。
  1. **JS なし**: `HtmlDocument`。
  2. **JS あり**: `blitz-vibey-script` の `ScriptDocument`(Boa)。
     外部スクリプトとモジュールの import は、ページと同じ
     `blitz_net::Provider` で同期的に取得した。
  3. **JS あり、スパイク側の代用品つき**: 2 に加えて、ページの import
     map をスパイクの取得側で解決し、`performance` を最小限で定義した。
     エンジンが持たないものを補って、その先で何に当たるかを見るため
     である。
- 読み込み後、ネットワークが空になり `poll` が変化を返さない状態が
  1.5 秒続くまで、`poll` と `resolve_and_settle` を回した。
- 描画は `anyrender_vello_cpu` で、ビュー全体を毎回 CPU で
  ラスタライズした。ほかの三つもソフトウェア描画である。
- ホイールは中央に `Pixels(0, -120)` を 30 回送り、イベント、`poll`、
  `resolve_and_settle`、描画までを 1 回の時間として測った。
- `probe.js` は、JS ありではページの中で評価し、JS なしでは同じ
  セレクタを `query_selector_all` で数えた。

## 結果

| | JS なし | JS あり | JS あり + 代用品 |
|---|---|---|---|
| HTML の取得 | 3.6 秒 | 4.2 秒 | 2.6 秒 |
| 落ち着くまで(取得を含む) | 5.4 秒 | 7.4 秒 | 5.8 秒 |
| スクリプトの取得 / 実行 | — | 12 本 1.5 MB / 1.6 秒 | 13 本 1.6 MB / 1.7 秒 |
| JS の捕まらなかったエラー | — | 7 | 6 |
| diff のセル | 146 | 146 | 146 |
| 要素数 | 4,219 | 4,219 | 4,219 |
| ホイール→描画 中央値 | 13.1 ms | 14.4 ms | 17.9 ms |
| 同 p90 / 最大 | 17.8 / 21.2 ms | 18.0 / 19.6 ms | 20.5 / 22.5 ms |
| うちスタイルとレイアウト(中央値) | 1.9 ms | 2.4 ms | 3.0 ms |
| 常駐メモリ(読み込み後) | 87 MiB | 173 MiB | 157 MiB |

- HTML の取得はこのセッションのプロキシ越しで、回ごとに 2.6〜4.2 秒
  揺れた。ほかの三つの「読み込み完了」とは同じ区切りではない。
- 146 セルは、サーバーが HTML に入れて返す部分である。CEF でも評価が
  早い回は 146 だった。残りの diff は、ページのスクリプトが取りに行く。

### 描画(JS なし)

- サーバーが返した部分は、レイアウト、diff の色分け、語単位の強調、
  行番号、タブ、ボタンまで Chromium とほぼ同じに見える。
- 見える違い:
  - ファイルツリーのフォルダとファイルのアイコン、変更の印が出ない。
  - ファイル絞り込み欄のプレースホルダ(「Filter changed files」)が
    出ない。
  - 一部のファイルで、行番号の列が広がる(`config.example.toml` の
    diff)。
  - ファイル名の横のコピーのアイコンが名前に重なる。
  - 末尾に読み込み中の印が出たまま止まる(続きはスクリプトが取る)。

### スクリプト

- **import map がない。** GitHub のモジュールは `react` などの裸の
  名前を `<script type="importmap">` で実 URL に対応づけている。
  エンジンはこれを読まず、`react` を取り込み元からの相対として
  `https://github.githubassets.com/assets/react` を取りに行き、404 に
  なる。7 個のエラーのうち 6 個がこれだった。
- **`performance` がない。** 残りの 1 個(`ReferenceError`)。
- **代用品で上の二つを補うと、次は `import.meta.url` で止まる。**
  webpack の実行時が公開パスを `import.meta.url` から決めようとして
  「Automatic publicPath is not supported in this browser」を投げる。
  エンジンのモジュールローダ(`src/runtime/modules.rs`)は
  `import.meta` を用意していない。これはエンジンの外からは補えない。
- ページに問い合わせた機能のうち、ないもの:
  `IntersectionObserver`、`ResizeObserver`、`MutationObserver`、
  `customElements`(定義済みのカスタム要素は 0)、`attachShadow`、
  `adoptedStyleSheets`、`execCommand`、`clipboard`、`indexedDB`、
  `serviceWorker`、`navigation`、`startViewTransition`、`popover`、
  コンテナクエリ、`:has()`、subgrid。あるもの: CSS のネスト、
  `position: sticky`。
- GitHub のページは、カスタム要素(Catalyst)と React で組まれている。
  `import.meta` を補っても、`customElements` と各種 Observer がない
  ところで止まると見込まれるが、確かめていない。

### Horizon との関係で確かめたこと

- Horizon が使う crates.io の `blitz-dom 0.3.0-beta.7` にも、要素の
  中に別の文書を持つ `SpecialElementData::SubDocument` がある。Blitz
  自身のブラウザアプリは、タブごとの `<web-view>` をこれで作っている。
- Blitz の main のワークスペースの版も `0.3.0-beta.7` のままで、
  crates.io の同じ版とは中身が違う(main はその後も進んでいる)。

## 描画命令の列として送る場合の量(JS なし)

別プロセスが描画命令を送り、ホストが再生する形の費用を見るために、
同じ文書を `anyrender::recording::Scene` に描き、`anyrender_serialize`
の `SceneArchive`(フォントと画像を ID で参照する形)に変え、その命令を
JSON にして測った。再生は記録したシーンを `anyrender_vello_cpu` に
流した時間である。1280×900、倍率 1。

| | 読み込み直後 | スクロールの 1 フレーム(中央値、30 回) |
|---|---|---|
| 命令の数 | 487 | 591 |
| 命令の JSON | 231 KB | 230 KB |
| 同、deflate(fast) | 59 KB | 33 KB |
| 記録 | 2.0 ms | 2.0 ms |
| CPU への再生 | 20.4 ms | 13.8 ms |
| 参照されるフォント | 8 個、計 4.06 MB(部分集合にしていない) | 最大 7 個 |
| 参照される画像 | 0 | 0 |

- 同じ大きさの画素は 1 フレーム 4.6 MB(RGBA)である。
- フォントは初めて使うときに一度送れば足りる。8 個の多くはこの機械の
  システムフォントで、ページの Web フォントがどれだけかは分けていない。
- 画像が 0 なのは、このページの画像がほぼインライン SVG のアイコンで、
  Blitz がそれを描いていないためである(上の「アイコンが出ない」)。
  アバターなどの画像が描かれるページでは画像の量が加わる。
- 命令の JSON は `anyrender_serialize` のもので、伝送用に作られた形式
  ではない。
- このページは diff が 146 セルの短い状態である。全 diff が入った
  ページでは測っていない。
- この計測を入れた回の「ホイール→描画」は中央値 39.8 ms だった。1 回
  ごとに、直接の描画に加えて記録、直列化、再生を足しているためで、上の
  表の 13〜18 ms と比べる値ではない。

## 測れなかったこと

- 文字入力、IME、選択、クリップボード、cookie の永続。
- ページのスクリプトが残りの diff を取りに行ったあとの描画と、その
  ときの速さ。スクリプトがそこまで動かなかった。
- GPU での描画。
