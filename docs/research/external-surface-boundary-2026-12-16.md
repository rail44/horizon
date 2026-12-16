# 拡張が起こしたプロセスにビューの一部を描かせる境界の形(2026-12-16)

## 問い

拡張が起こしたネイティブのプロセス(ブラウザエンジンなど)に、拡張の
ビューの中の矩形の中身を描かせたい。ホストが合成し、パレットや
モーダルはその上に描かれ、ほかの要素と同じくクリップされスクロール
する。そのとき、ホストとそのプロセスの間の境界はどんな形を取り得るか。

この文書は観察の記録で、どの形を採るかは書かない。

## 方法と確かさ

サブエージェント 3 体が 2026-12-16 に調べ、その報告をまとめた。報告の
全文(英語、出典つき)は隣のディレクトリにある。

- `external-surface-boundary-2026-12-16/os-mechanisms.md`: OS と表示系
- `external-surface-boundary-2026-12-16/precedents.md`: 先行例
- `external-surface-boundary-2026-12-16/horizon-host.md`: Horizon の今

報告の印は **[V]** が一次資料を読んだもの、**[S]** が二次資料や要約を
通したもの、**[M]** が記憶で未確認のもの。報告が引く `B/`、`E/` の
パスはセッションのスクラッチ領域で、今は残っていない。

何も実行していない。費用はどれも構造から読んだもので、実測ではない。

## Horizon の今

詳細と行番号は `horizon-host.md`。

- ウィンドウ全体が一つの Blitz 文書で、パレット、ダイアログ、ベールは
  CSS の z-index でペインの上にある。ウィジェットの描画は通常のシーン
  の一部で、祖先のクリップとスクロールが効く。
- GPU の画素を載せる経路は、ネイティブのビューにだけある。端末は
  `blitz_dom::Widget` で、`paint()` が受け取る文脈から wgpu のデバイス
  を得て、`wgpu::Texture` を登録する。
- **登録したテクスチャは毎フレーム vello のアトラスへコピーされる。**
  anyrender_vello が毎フレーム全部を dirty にする。端末の設計文書の
  実測で 1 フレーム約 1.5 ms。形式は `Rgba8Unorm`、アルファは
  非乗算の前提、アトラスの上限は 8192。
- wgpu 30 には取り込みの入口がある(`create_texture_from_hal`、Vulkan
  の `texture_from_dmabuf_fd`、Metal の `texture_from_raw`)。dmabuf の
  ほうは単一プレーンだけで、同期の拡張は有効になっていない。Horizon
  はレンダラを既定の設定で作っており、dmabuf のデバイス機能を要求して
  いない(推定)。
- **拡張の境界を越える「描けるもの」はない。** `guest.rs` は、描画
  ウィジェット、入力欄でない要素の IME、テキストの貼り付けと
  クリップボード、ページの選択を、越えないものとして挙げている。設計
  文書は、自分で描くビューを「後で、やるなら Canvas 2D の部分集合で」、
  自前のプロセスで動くビューとパッケージが持ち込むバックエンドを
  「待ち」としている。
- 拡張へのイベントは、UI スレッドでの同期的な wasm 呼び出しである
  (上限 5 秒。wake の待ちは中央値 15 ms と設計文書にある)。キー、
  ポインタ、ホイール(行か画素)、IME、ドラッグ、フォーカスが届く。
- `process` は標準入出力のバイト列だけで、fd の受け渡し、ソケット、
  共有メモリはない。起こしたプロセスはサンドボックスの外の子で、
  リソースが落ちると終わる。`hosted-sessions` と `jobs` は、ペインが
  閉じたあとも拡張のインスタンスを生かす。
- ホストとデーモンの間は `horizon-wire`(Unix ソケット上の remoc、版の
  照合つき)。端末のデーモンが送るのはセルで、画素や fd を運ぶ IPC は
  今はない。
- ウィンドウなしの検証では、CPU レンダラはデバイスを貸さず、登録
  テクスチャは透明に描かれる。GPU のオフスクリーンの検証は Vulkan か
  lavapipe が要り、`sandboxed` プロファイルの外にある。

## 観察された形

「何が境界を越えるか」で分けた。先行例の出典は `precedents.md`、
仕組みは `os-mechanisms.md`。

| 形 | 越えるもの | ホストのシーンの中で上に描けるか | 先行例 |
|---|---|---|---|
| 1. OS のウィンドウやレイヤー | レイヤー木を指すトークン、子ウィンドウ | ホストのシーンを上下のレイヤーに割ったときだけ。子ウィンドウでは不可 | Flutter のプラットフォームビュー(HC、HCPP)、GtkGraphicsOffload、wry の子 webview、macOS の CAContext/CALayerHost、Android の SurfaceControlViewHost |
| 2. フレームごとの GPU バッファのハンドル | dmabuf の fd、IOSurface の Mach の権利 | 描ける(テクスチャになる) | CEF `OnAcceleratedPaint`、Electron の共有テクスチャ、WebKit の Web プロセス→UI プロセス、WPEPlatform、WebKitGTK→`GdkDmabufTexture`、Qt WebEngine |
| 3. CPU の画素 | 共有メモリ、ビットマップ | 描ける | CEF `OnPaint`、`WPEBufferSHM`、wl_shm、kitty graphics |
| 4. 既存の表示プロトコル一式 | 2 か 3 のバッファと、間合い・リサイズ・入力・IME・クリップボード・ポップアップの取り決め | 描ける | Wayland。アプリが子に対してコンポジタになる例: Chromium Exo、Qt Wayland Compositor、casilda、wayvr、emskin |
| 5. コンポジタのフレーム | クアッドの並びと資源の参照 | 描ける | Chromium viz(OOPIF、ゲストビュー)だけ |
| 6. 描画命令の列 | 表示リスト、グリッドの描画イベント | 描ける(ホストがラスタライズする) | Firefox の WebRender、Neovim の ui-ext |
| 7. 保持される木 | DOM やウィジェットの木 | 描ける | VS Code の webview、Horizon の今の拡張 |

- **5、6、7 は、他所のブラウザエンジンを載せられない。** 5 は一つの
  コードベースの内部形式、6 は生産側がその語彙で出力できることが要り、
  7 はホストがその木のレンダラを持つことが要る。Zed の拡張の提案は 7 の
  形で、webview を対象外と明記している [V*]。
- **1 はシーンを割ることを求める。** Flutter は Android に 4 つの方式を
  残しており、どれも他を置き換えられなかった [V]。OS が合成する方式は
  ネイティブの入力、IME、アクセシビリティがそのまま効くが、クリップ、
  角丸、不透明度、フィルタが境界で止まり、二つの合成の同期が要る。
  GtkGraphicsOffload も同じ除外を文書にしている [V]。macOS の
  CAContext/CALayerHost は非公開 API である。
- **2 と 3 が運ぶのは表示だけである。** CEF のオフスクリーン、
  WPEPlatform、Electron のどれも、ポインタとキーとフォーカス、IME、
  カーソル、ポップアップ、ドラッグ、アクセシビリティ、クラッシュの通知
  に、別々の口を持つ [V]。
- **4 は Linux だけにある。** WPE には
  `wpe_display_wayland_connect(name)` があり、Chromium は
  `wl_display_connect(nullptr)` で、必須は `wl_compositor`、`wl_shm`、
  `xdg_wm_base` だけである [V]。macOS の CEF と WPE に Wayland の
  クライアントはない [M]。

## 表示のほかに、どの形でも決めることになるもの

2、3、4 の先行例が、表示とは別に持っていたもの。

- **バッファの寿命。** 3 通りを見た [V]。コールバックの間だけ有効で
  写す(CEF、プール)。上限 10 のプールに対する明示の `release()`
  (Electron)。登録したバッファに、frame-done とフェンスつきの release
  を返す(WebKit、WPE)。
- **形式の取り決め。** fourcc、修飾子、プレーン、色空間、アルファ、
  上下の向き、倍率。dmabuf の中身はプロトコル上は乗算済みで、vello の
  前提と逆である。
- **同期。** NVIDIA が暗黙のフェンスを守らず、描く前に読まれるという
  報告がある [S]。明示的同期のために wgpu のフォークを固定している例
  (Stardust)がある [V]。WPE は古い明示同期のプロトコル、Chromium は
  drm-syncobj を話す [V]。
- **フレームの間合い。** ホストが begin-frame を送る(CEF
  `SendExternalBeginFrame`、OBS が使う)、生産側が出して frame-done で
  押し返す(WebKit、WPE)、固定の率(CEF `windowless_frame_rate`)。
  Wayland ではフレームコールバックをいつ返すかをホストが決め、隠れた
  子を止められる。
- **リサイズ。** 「ホストがこの大きさで並べた」と「このバッファはその
  大きさのもの」を対にする取り決めは、viz(`LocalSurfaceId` と期限)と
  Wayland の configure/ack にしか見つからなかった [V]。CEF は
  `WasResized` のあと非同期に描く。
- **ポップアップ。** `<select>` の一覧は、二つめのバッファと矩形
  (CEF `PET_POPUP`、Electron)か、別のサーフェス(Wayland の
  `xdg_popup`)として届く。利用側が最も実装していない項目で、OBS では
  TODO である [V]。
- **入力。** 座標の変換、キー、フォーカスの出入り、ポインタの捕捉、
  スクロール。利用側は皆この変換の層を書いている [V]。
- **IME。** どの先行例でも、表示とは別の双方向の取り決めである [V]。
  変換中の文字列、確定、取り消しが入り、キャレットと文字の矩形、
  周囲の文字列、入力の種類が戻る(CEF の `Ime*` と
  `OnImeCompositionRangeChanged`、`WPEInputMethodContext`、Wayland の
  `text-input-v3`)。
- **カーソルの形、クリップボード、ドラッグ、アクセシビリティ。**
  それぞれ別の口。アクセシビリティは Wayland のプロトコルにもない [M]。
- **クラッシュと寿命。** 通知の口と、その間ホストが何を描くか。生産側
  が死んだあとの最後のバッファの有効性は、読んだ範囲に記述がなかった。
- **CPU の画素の経路。** GPU の経路を持つ先行例は、どれも CPU の画素の
  経路を並べて残している [V]。

## プロセスの境界をまたぐ取り決めとしての先行例

- **CEF、Servo、Qt WebEngine の埋め込み API は、ホストのシーンを持つ
  プロセスの中で使われる。** プロセスの分割はエンジンの内側にある。
  CEF の `OnAcceleratedPaint` はブラウザプロセス(ここでは拡張の子)で
  呼ばれ、ハンドルはその間だけ有効なので、ホストへ届けるにはもう一段
  要り、コピーが必須になる [V]。
- **バッファと入力と IME の取り決めを、公開されたプロトコルとして
  プロセス間で運んでいるのは、読んだ範囲では Wayland だけだった。**
  ほかは WebKit の内部 IPC である。WebKitGTK の UI プロセスと Web
  プロセスの間は、バッファの登録、`frame(バッファ, 損傷, フェンス)`、
  `FrameDone`、`ReleaseBuffer` という最小のフレームの取り決めを示して
  いる [V]。
- **アプリが子に対して Wayland のコンポジタになる実装の大きさ**: smithay
  の最小例 smallvil が 1,373 行、smithay のレンダラを使わない wayvr が
  約 6,000 行、wlroots の上の casilda(フォーク)が約 2,000 行 [V]。
  避けられない仕事は、ソケットとクライアントの寿命、サブサーフェスを
  含むサーフェスの木、xdg のトップレベルとポップアップ、バッファの
  取り込みと解放、フレームコールバックの計画、フォーカスとシリアルを
  持つ seat、ホストの入力と IME の翻訳、クリップボードの橋、カーソル。
  wgpu のテクスチャへ描く Rust の例は見つからなかった。emskin は
  smithay のフォークを固定している [V]。
- **macOS で公開 API で組めるのは、IOSurface を Mach の権利で渡して
  Metal のテクスチャにする経路である。** 子が親へその権利を渡す具体的
  な手順は確かめていない。公開の `CARemoteLayerServer/Client` が SDK に
  あるが、制約は調べていない。
- **バイト列の上の取り決めの例**: Neovim の UI プロトコルは、グリッドの
  描画イベントと、任意で外に出す意味的なウィジェットの二段を混ぜ、
  能力の取り決め、`flush` による原子性、「リサイズは依頼で、答えは
  イベント」を持つ [V]。kitty graphics は、画素の実体を名前(ファイル、
  共有メモリ)で指す命令を帯域内で送り、ホストはその名前を信用しない
  規則を持つ [V]。

## 確かめられなかったこと

- Chromium の設計文書、OOPIF のキー・カーソル・クリップボード・ドラッグ
  の経路 [M]。
- ウィンドウつきの CEF が最小の私設コンポジタに対して正しく動くか。
  Linux の CEF の共有テクスチャが X11 か Wayland の Ozone を要るという
  報告 [S]。
- libwayland の `WAYLAND_DISPLAY`/`WAYLAND_SOCKET` の扱い(取得できず)。
- Apple の文書全般: `CARemoteLayerServer` の制約、ExtensionKit、子から
  親への Mach の権利の渡し方。
- WPE のドラッグとリサイズの対(見つからなかったが、ないとは確かめて
  いない)。smithay の text-input が、ホスト自身を入力メソッドとして
  子に供給する使い方をどこまで支えるか。
- casilda の上流(gitlab.gnome.org に届かず、フォークを読んだ)。
- 費用の実測は一つもない。
