# エージェントのコアと拡張の境界、会話とセッション

Status: 進める順序の 1〜6 は実装済み。未決は下の UI のみ。調査は
`docs/research/agent-frameworks-core-and-extension-2026-11-23.md`(pi・Mastra・
eve・Flue の部品ごとの実装と、Horizon との対照)。下の「段」と「ツール」は、
エージェントのループを oi-kit の上に組む形(`docs/agent-oikit-runtime-design.md`)で、
oi-kit の operation・`ToolProvider`・`ToolApproval` に置き換わる。

## 目的と範囲

組み込みエージェントのコードを、二つに分けた形に整える。

- **コア**: 多くのエージェントのフレームワークに共通する部分。ループ、プロバイダとモデル、ツールの実行、会話の記録、compaction、中断と入力の待ち行列がこれに当たる。
- **カスタマイズのモジュール**: 挙動を変える部分。承認の方針と judge、継続の判断、role と skill、knowledge、board と wiki のツールがこれに当たる。

さしあたりは同じ crate の中のモジュールとして分ければよい。ただし、境界は後で別プロセスや wasm へ切り出せる形にしておく。あわせて、コアの部品には、調査で確かめたフレームワーク間の共通のやり方を取り入れる。

会話の分岐は、エージェントセッションという抽象を「会話」と「セッション」に分けることで実現する。用途は二つある。過去のメッセージを書き直して再実行することと、ある時点から別の試みを並べて走らせることである。

MCP は範囲外とする。ツールの口(下の「ツール」)が、後から足せる形になっていればよい。

## 境界の条件

コアとモジュールの間を通るものは、次の条件を満たす。

- **データだけを渡す。** 値は所有権を持ち、serde で送れるものに限る。`Rc`・クロージャ・`&'static`・`SessionLoopState` への参照は渡さない。
- **判定は保留できる。** 可否の判定は非同期に返る(人間の承認を待てる)。
- **組み立てはセッションごとに行う。** モジュールの一覧は、セッションを作るときに組み立てて渡す。今の `roles::register_external`・`skills::register_external_skill_sources`・`tools::register_external_tools` のようなグローバル static への登録はやめる。

## 段

コアは、ループの決まった位置でモジュールを呼ぶ。段の型は Rust の trait で表し、モジュールは使う段だけを実装する。段は、今あるカスタマイズが実際に使う位置から決めた。

| 段 | いつ | モジュールが返すもの | 実装 |
|---|---|---|---|
| 解決 | セッションの開始時と、worktree に移ったとき | system prompt の名前付きの節、提供しないツール | `SessionModule::sections`・`withholds_tool`、まとめるのは `session_prompt::resolve`。crate の外の拡張は `PackagesBuilder::sections` で節(`PromptSection`)を足し、組み込みの節より前に並ぶ |
| context | 要求を組み立てる前に毎回 | 新しく伏せるツールの結果(元の記録は変えない) | `SessionModule::context`(`TierOneClearing`)、伏せるのはコアの `ClearingState` |
| 可否 | tool call ごと | 許可 / 拒否(理由つき)/ 人に回す(`verdict`)。人に回す前に引き受けて後で答える(`review`) | `TierPolicy`・`JudgeModule`、門は `tools::gate` |
| 継続 | ラウンドがツール呼び出しなしで終わったとき | 終える / 続ける(追記するメッセージつき) | `SessionModule::after_round`(`DecisionContinuation`) |

モジュールの一覧は、セッションを始めるときに `horizon-agent-host` が一度だけ組み立て(`modules::Modules::compose`)、provider とツールの状態の両方に渡す。

観測の段(イベントごとに副作用だけを持つ段)は置いていない。イベントの記録と ACP への写しはコアの持ち物で、モジュールとして差し替える必要が無い。イベントを見たいモジュールが現れたときに足す。

コアの system prompt は、名乗り(「You are a coding agent.」)と、セッションを始めた環境(作業場所、日付、OS、Git とそのブランチ)だけである。話し方や壊す操作の確認など Horizon 自身の指針は、`horizon-agent-acp` が拡張として足す節で、ツールに固有の指針はツールの説明にある(ボード #114)。

「解決」の段では、モジュールは節とツールを宣言するだけで、system prompt やツール一覧を直接書き換えることはしない。コアは前回のモデル呼び出しとの差分を取る。最初に送った system prompt とツール一覧はそのまま送り続け、変わった分は会話の後ろに追記するメッセージとして伝える。こうすると送る先頭部分が毎回同じになり、プロバイダのプロンプトキャッシュが効く(調査の §2「プロンプトキャッシュと先頭部分の固定」。pi・eve・Flue が同じ形をとる)。Anthropic の wire では、system・最後のツール・最後のメッセージに `cache_control` を置く(rig の `with_prompt_caching`)。

先頭部分が変わりうるのは、セッションが worktree に移ったとき(作業場所と、それに従う節)である。そのとき新しく解決した節とツールはモデルに最後に伝えたものと比べ、加わった節の本文・外れた節の見出し・使えなくなったツールの名前を、環境の通知と同じ区切りで会話に追記する(`providers::rig::session::environment`)。

先頭部分は、セッションを最初に始めたときに記録する(`Event::PromptPrefixFixed`:名乗りと環境から作る system prompt の材料、節、ツール一覧)。セッションを立て直したとき(子プロセスの起動、resume)も、記録した先頭部分をそのまま送る。その時点の環境で解決した節とツールは、worktree に移ったときと同じく、モデルに最後に伝えたものと比べて変わった分を会話に追記し、伝えたものを記録する(`Event::PromptChangesTold`)。日付・ブランチ・AGENTS.md の書き換えも、こうして会話で伝わる(ボード #106)。その時点で解決したツールのうち先頭部分にないもの(MCP サーバーが増やしたもの、ビルドで増えたもの)は、モデルが呼べるのは提示されたツールだけなので、先頭部分のツール一覧に足して記録し直す。ツールが増えたその要求だけはキャッシュが効かない(ボード #117)。

「可否」の段は保留できる形にする。承認の tier(`policy.rs`)と judge は、この段に付くモジュールになる。

## ツール

閉じた match(`tools::synchronous::SynchronousTool`、`execution::execute_synchronous` の分岐の連鎖)を、一つの trait に置き換える。ツールは次の四つを持つ。

- 定義(id・説明・入力の schema)
- 承認の分類(Contained / BoundaryCrossing / AlwaysAsk)
- 実行。入力・中断のシグナル・途中経過の送り先を受け取り、出力を返す。
- 出力の上限と、上限を超えたときの扱い

board のツールが `BoardHost` という別の口で入っている形もこの trait にそろえ、外部のツールと同じ一覧で扱う。MCP のツールも、後から同じ一覧に加えられる。

## 会話とセッション

### 会話

会話は entry の木である。

- **entry の識別**: 各 entry は `id` と `parent_id` を持つ。
- **entry の種類**: 入力、応答、ツールの告知と結果、clearing、枝の移動(`Rewound`)、モデルと reasoning effort の変更(`ModelSelected`・`ReasoningSelected`)を entry として持つ。モデルと effort は利用者が選んだときに記録され、セッションを立て直したときは、枝の上の最後の選択を `horizon-agent-host` が解決し直して provider に渡す(記録はし直さない)。
- **組み立て**: 一つの葉から根へたどった列が、その枝の会話である。プロバイダに送る履歴は、この列から組み立てる。
- **保存**: 記録は今と同じ JSONL に追記する。entry が親を指すので、event log の版は上がる(v5)。親が無い record(judge の verdict)と、親が読めなかった record(読み飛ばした行を指すもの)は、同じセッションの sequence で一つ前の record に続くものとして読む。DuckDB の projection も親を持ち(projection の schema 3)、incremental resume は projection から同じ枝をたどる。

horizon-agent-host と horizon-agent の側の frame(`frame::AgentFrame`)は、確定したもの(メッセージ、tool call、承認、状態)だけを持つ。streaming の delta は記録には残るが、frame の item にはしない。delta を並べて画面に描くのは、shell の fold と ACP の mapper がそれぞれ event から行う。

### セッション

セッションは、会話の一つの葉に付いて動く実行である。持つものは worktree、ツールの状態、入力の待ち行列、承認待ち、モデルの選択。セッション ID と worktree の名前の結びつきは今のまま保つ。

### 二つの操作

- **葉を移す(書き直して再実行)**: 同じセッションが付いている葉を、過去の節から生やした新しい枝へ移す。元の枝は木に残る。
- **新しいセッションを付ける(並べて試す)**: 指定した節に新しいセッションを付ける。元のセッションはそのまま動く。セッション同士の系譜(`docs/session-relationship-design.md`)には、どの節から生まれたかを加える。

ACP(v2、`agent-client-protocol-schema` 1.19.0 の unstable feature `unstable_session_cursors`・`unstable_session_fork`)では、agent が会話の位置を cursor として告げ(`cursor_update`)、client はその cursor を `session/fork` に渡して新しいセッションを作る。cursor を受け取るメソッドは `session/fork` だけで、同じセッションの位置を戻す操作は ACP に無い。

- **新しいセッションを付ける**: `session/fork` で行う。`horizon-agent-host` は `session.fork` を広告し、決着した位置の後に最初に来る user メッセージの直前に cursor を置く(anchor は `user_message`・`before`)。`cursorId` を省くと、ターンの間にあるセッション全体を写す。
- **葉を移す**: ACP に当たる操作が無い。拡張の `_horizon/rewind_session` で行っていたが、Horizon の拡張とともになくなった(`docs/agent-stdio-child-design.md`、board #114)ので、いまは操作が無い。それで書かれた `Event::Rewound` の record は、移り先の位置の record を親として新しい枝を始めるものとして読まれる。`Rewound` は枝ごとに新しい印を持ち、それ以降のメッセージと cursor の ID にはその印が付くので、捨てた枝の ID と重ならない。

### 分岐できる位置

分岐できるのは、決着した位置だけとする。そこまでの event を畳んだとき、受け付けただけの入力も、開始して結果の出ていない入力も無く、ターンが開いていない位置である(`event_log::Settled`)。ターンの途中で次の入力を受け付けた場合、その入力の前には分岐できる位置が無い。

途中の tool call や承認待ちを写さないので、写した履歴の末尾が結果のない tool call で終わることがない。以前の探索の子への履歴の写し(`docs/agent-explore-design.md` の Fork seeding)は、この形の末尾が chat template を壊して撤去された。

### ファイル

決着した位置を離れるときに、セッションの作業場所の状態を git に記録する(`horizon-agent-host` の `checkpoint`)。

- **記録の時機**: 決着した位置にいるセッションが、入力か user メッセージを受け取ったとき。その時点で履歴の末尾にある record が、記録の鍵になる。その後の待ち時間に手で直したファイルも記録に入る。
- **記録の作り方**: 一時的な index に `add -A` し、`write-tree` と `commit-tree` で commit を作る。親は記録した時点の `HEAD` である。commit は Horizon 専用の ref(`refs/horizon/checkpoints/<セッション>/<record>`)に置く。利用者のブランチ・index・作業中のファイルには触れない。
- **新しいセッションを付けるとき**: 分岐する位置を含む、決着した位置の続く区間の中で、最も新しい記録を使う。cursor を省いてセッション全体を写すときは、その場で記録する。元のセッションの作業場所が git の管理下にあれば、新しいセッションは専用の worktree を持つ。記録の親の commit から worktree を作り、記録の tree を展開するので、元で commit されていなかった変更は、新しい worktree でも commit されていない変更として現れる。その worktree は、新しいセッションの最初の record(`EnvironmentActivated`)として記録する。
- **葉を移すとき**: 「会話だけ戻す」か「ファイルも戻す」かを選べる。ファイルも戻す場合は、移り先の節の tree を worktree に展開する。`HEAD` とブランチは動かさない。
- **記録を消すとき**: セッションが終わり、その worktree を片付けたときに、そのセッションの ref を消す。worktree に作業が残って片付けなかった場合は、ref も残す。worktree を持たないセッションは、終わったときに消す。

戻らないものもある。worktree の外への副作用と、`.gitignore` に入っている物(`target/` など)である。また、git の管理下にないディレクトリでは、ファイルは分岐しない。

## コアの部品に取り入れるもの

調査の対照表(11247752 時点)と照らして、コアの部品に入れるものは次のとおり。

- **プロンプトキャッシュ**: 上の「解決」の段の形と、Anthropic の `cache_control`。
- **ツール**: 中断のシグナルは、時間のかかるツール(bash・web・task)には background の登録を通じて届いている。外部のツールは host 側で時間の上限つきで動き、同期のツールは上限つきのローカルな処理である。途中経過を UI に流すことと、tool call の入力の部分 JSON を UI に流すこと(2026-10-20 の rig 0.44 への移行で、完成した tool call を一度だけ出す形にした)は、UI の段階で扱う。
- **出力の上限で止まった場合**: その応答の tool call は実行せず、再発行を促すエラー結果を返す。
- **モデルの情報**: `max_tokens` は 32768 と、catalog がそのモデルの最大出力として載せる値の小さい方にした(`RigAgentConfig::output_cap`)。料金は usage の表示と一緒に扱う。
- **usage と料金**: ACP に載せて UI に出す。今は記録するだけで、ACP への写しで捨てている。
- **edit**: 各編集を元のファイルに当て、編集どうしの重なりを禁止する。完全一致で失敗したら、正規化して当て直す(pi と eve の形)。
- **read**: 画像を読めるようにする。
- **grep**: 位置だけでなく、行の内容も返す。
- **skill**: `.agents/skills` も探し、`skill_read` が repository の skill のディレクトリを返すようにした(本文が相対パスで参照するファイルは `fs_read` で読む)。frontmatter は YAML として読む(`serde-saphyr`)。

compaction の要約(Tier 2)は、`docs/agent-compaction-design.md` が保留としているので、ここには入れない。会話の木に compaction の entry を置ける形にしておく。

## 進める順序

1. ツールの trait を入れ、今のツールをその上へ移す。board のツールも同じ一覧に入れる。
2. 段の trait を入れ、承認・judge・継続・clearing・prompt の節をその上のモジュールにする。グローバル static への登録を、セッションごとの組み立てに替える。
3. 先頭部分の固定と `cache_control` を入れる。
4. 会話の木とセッションを分ける(event log v5、ACP の cursor)。
5. ファイルの記録と、二つの分岐の操作を入れる。
6. 上の「コアの部品に取り入れるもの」の残りを入れる。

## 未決

- 分岐を操作する UI(エージェントの view のどこで、どの節を選ぶか)。
