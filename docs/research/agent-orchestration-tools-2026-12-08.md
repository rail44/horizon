# エージェント間連携とタスク管理: 他ツールの調査(2026-12-08)

オーナーの依頼は「orcaなどのツールを参考に、エージェント間連携やタスク管理の機能を見直したい」である。動機は次のとおり(2026-12-08、オーナーの発言):

> タスクをこなしていくのに、ユーザーがエージェントを選んで指示して、のような作業が定型化しているため。難易度や種別に応じて適切なエージェントとモデルが選択された状態で、レビューや取り込みまでワークフロー化したい

本記録は設計の材料であり、観察だけを記す。推奨は書かない。

同じ日にオーナーが決めたこと:

- エージェントとモデルの選択は、下の 2.1 の分類のうち「classifier が近い」。
- 取り込みは「まずは人が取り込むのでよい」。
- ボードは「再利用出来るコードは使っていいけれども、ボード自体はあまり上手く使えていないのでゼロベースでよい」。
- 分類の時点は「ワークフローの中でエージェントを起動したタイミングで、用いるハーネスとモデルを選択するような形」。
- 選ぶ対象は「エージェントビューが扱えるエージェントは対象にできると嬉しい」。
- 今の使い分けは「単に難易度や、判断がどの程度生じるかで、opus 5.5 / deepseek v4.1 flashを使い分けていましたが、ヒューリスティックだと思います」。判断が生じるタスクには、強いモデルに任せるものと、オーナーに相談が来るものの両方がある。
- 進行を握るのは「coordinatorがhorizon上のタスク管理機能とやり取りをする形の方がイメージに近かった」。coordinator が握る形と Horizon が握る形は「二律背反ではない印象」。
- フローは「機構として柔軟にフローを定義できるといい」「ある程度構造として書ける形を想定していました」。

- 判定は「フローが段階を満たしたかどうかをdecision modelで判定する案」。段階ごとの終わり方と、タスク全体の取り込み待ちの条件の両方に使う形で草案に入れた(どちらを指すかは未確認)。

この形を設計として書いたものが [../task-workflow-design.md](../task-workflow-design.md) である。

## 調べ方と確度

- 調査はサブエージェント(Opus)が行い、本記録はその報告をまとめたものである。まとめた者は一次資料を直接読んでいない。
- Orca は公式ドキュメント(orca.dev)と repo の skill ファイルを読んだ報告による。
- 独立系ツールの star 数・ライセンス・最新リリースは、2026-12-08 に GitHub API から取った値である。README と docs の読み取りのうち、取得し直して確かめたと報告されたのは OpenChamber の Auto、Traycer の selection guide、T3 Code の `delegate_task`、Gas Town の Refinery である。それ以外の「X は無い」は、読み落としの可能性がある。
- ベンダー製品のうち、取得し直して確かめたと報告されたのは、Cursor の改名と買収の告知、Codex app の ChatGPT desktop app への統合、Jules の終了、GitHub Auto model selection の定義文、Cursor Router、Kiro の model cascade である。多くの docs ページには日付がない。
- 論文は abstract だけを読んだ報告による。
- 「二次資料」と書いたものは、ブログや報道だけが出所である。「未確認」は一次資料が見つからなかったものである。

## 1. Orca(stablyai/orca)

orchestration は Experimental で、設定で有効にして使う。出典は https://orca.dev/docs/cli/orchestration 。

### データモデル

| 名前 | 定義 |
| --- | --- |
| Run | 連携の名前空間と受信箱。ワーカーの配置やスケジュールはしない |
| Task | spec・依存関係・状態(`pending` / `ready` / `dispatched` / `completed` / `failed` / `blocked`)を持つ作業項目 |
| Dispatch | Task を 1 つのターミナルで実行する 1 回の試行。`worker_done` を受け取る権限はこれが持つ |
| Message | 受信箱のメール。種別は `status`・`dispatch`・`worker_done`・`escalation`・`question`・`heartbeat` など |
| Decision gate | coordinator が持つ質問。解決されるまで Task を止める |

状態の保存場所は、一次資料に書かれていない。

### 流れ

1. coordinator が `task-create` で Task を作り、`worker-start --task <id> --worktree current|new-child|new-top-level --agent <id> [--model] [--effort]` でワーカーを起動する。
2. coordinator はターンを終える。ワーカーが報告・質問・停止すると Orca が coordinator を起こす。
3. ワーカーは `send --type worker_done --task-id --dispatch-id --outcome succeeded|failed` を、失敗時も含めて 1 回だけ送る。`failed` は「終えられなかった」の意味で、結果が悪いだけなら `succeeded` である。
4. ワーカーの質問は `ask`。既定はすぐに戻り、ターンを終えると回答がメールで届く。`--wait` でブロックして待つ。
5. ワーカーが報告せずに終了すると、Orca が Dispatch を失敗にして Task を `ready` に戻し、coordinator にメールする。

### そのほか

- 配送: ターミナルのエージェントの入力欄に文字を打ち込まない。エージェントが `check` を実行して読む(FIFO で 1 通ずつ、読むと処理済みになる)。`send` の受領は「保存された」の意味である。
- コマンドの教え方: `skills/orchestration/SKILL.md` は stub で、`orca skills get orchestration` が実行中のバージョンに合ったガイドを返す。ワーカーには連絡方法を書いた前文が注入される(`dispatch-show --preamble` で表示できる)。
- 再試行: `worker-start --retry-of <dispatchId>`。1 つの `--retry-of` の連鎖で起動の失敗が 3 回続くと Task が失敗になる。ワーカー自身の失敗報告はこの回数に数えない。
- ネスト: ワーカーがワーカーを起動できる。深さの既定は 4。並行数の上限は見つからなかった。
- 承認: ワーカーが permission prompt で止まると、escalation が prompt を名指しする。coordinator は `deny` でき、`approve` は利用者が設定で許した場合だけできる。
- 人間向けのタスク管理は別系統である。Tasks sidebar は GitHub Projects のカンバンで、カードや Linear の issue から worktree を作る(https://orca.dev/docs/review/github 、https://orca.dev/docs/review/linear )。orchestration の Task 一覧とは別物である。
- 通知: エージェントが作業中から idle になると、システム通知・音・worktree のチップで知らせる(https://orca.dev/docs/notifications )。
- 見つからなかったもの: `task-create` の依存の書き方、タイムアウトの値。

## 2. 定型作業を自動化する仕組み

### 2.1 エージェントとモデルの選択

独立系ツールでは「人がタスクごとに選ぶ」が全ツールの基本である。自動化の形は次のように分かれる。

| 形 | 採用例 | 仕組み |
| --- | --- | --- |
| 役割ごとに固定 | Claude Code subagents、Codex、opencode、Factory Missions、spec-kit workflows、Gas Town cost tiers | 定義ファイルの `model` 欄。Factory は `workerModel` / `validationWorkerModel` を分ける |
| 起動の種類ごとの preset | Agent of Empires | suggestion の種類ごとに agent・worktree・sandbox・プロンプトを決める |
| 自然言語の規則をエージェントが読む | Traycer `~/.traycer/agent-selection-guide.md`、Paseo の profile の "When to use" | エージェントを起動する側のエージェントが、文章の規則に従って選ぶ |
| プロンプトごとの classifier | OpenChamber Auto、Kilo Auto Model、Cursor Router、GitHub Copilot Auto、Warp `auto-*`、Devin Adaptive、Linear | 分類してからモデルを決める |
| 行き詰まったら上位モデルへ | Kiro model cascade、Factory Router、task-master の `fallback` | 安いモデルで始め、停滞や失敗で上げる |

個別の記述:

- **OpenChamber Auto**: classifier「Jev」がプロンプトを Trivial / Research / Implement / Hard に分類する。カテゴリは編集でき、それぞれに model・thinking・agent を割り当てる。「Jev sorts prompts by reading the category names and descriptions, so the descriptions work as instructions.」確信度 60% 未満、4 秒超過、カテゴリに model が無い場合は fallback の model を使う。メッセージごとに分類し直す。docs ページの初回コミットは 2026-09-27。
- **GitHub Copilot Auto**: 「One system tracks real-time system health and availability, while the other evaluates task complexity … routes the task to the optimal model」。モデルの切り替えは cache の境界でだけ行う。VS Code は 2026-05、Copilot CLI は 2026-06-30、cloud agent は 2026-05-14 から。根拠として出しているのは「gains in token efficiencies with no quality regression」だけで、数字はない。
- **Cursor Router**(2026-07-22): 「analyzes each request and sends it to the right model for the job」。モードは Intelligence / Balance / Cost。
- **Kiro model cascade**(2026-11-06): 「Every session starts on an initial model … Today, handoffs only go up」。昇格の契機は進捗の停滞の検知である。
- **Amp**: 難易度の段階をモデルに対応させる Dial を 2026-07-09 に入れ、07-29 に「69% の利用者が既定から変えなかった」と書き、11-12 に Dial をやめてモデル選択に戻した(11-12 の記事はミラーだけを確認)。
- **Antigravity Orchestrator**: docs は「isn't a router that classifies your prompt upfront」と書く。planner と executor の固定の 2 モデルである。
- **定義した model が効かない報告**: Claude Code と Codex で、subagent の設定が無視されて親のモデルを継承したという利用者の報告がある(二次資料)。
- ラベルからモデルへの対応表を文書にしているツールは見つからなかった。Symphony と Sortie のラベルは、対象にするかどうかだけを決める。

実測:

| 出典 | 内容 |
| --- | --- |
| arXiv 2611.24324(2026-11) | SWE-bench Verified、open-weight 36 モデル。小さいモデルから始める cascade が、精度を落とさずに GPU 時間を 16.4%(最大 33%)減らした。学習なしで oracle の router に「nearly matches」 |
| arXiv 2608.04804(2026-08) | SWE-bench Pro の Python 266 件。159 件を解決(最良の単一モデルは 158 件)、解決あたりの費用は約 1/5。router を外した対照は router ありと同点 |
| arXiv 2605.18859 | abstract に数字なし |

論文が示しているのは同じ精度での費用の削減で、精度の向上ではない。ベンダーの router は数字を出していない。

### 2.2 ワークフローの定義

| 形 | 採用例 | 状態の置き場所 | 遷移の契機 | 失敗と人の関門 |
| --- | --- | --- | --- | --- |
| tracker の状態が state machine | OpenAI Symphony、Sortie、geserdugarov/agent-orchestrator、Linear の delegate | tracker(Sortie は SQLite) | orchestrator が poll し、エージェント自身が ticket を動かす | Symphony: backoff `min(10000·2^(n-1), 300000)` ms、stall timeout 300 s、「Human Review」状態で停止 |
| ボード + 終了時のツール呼び出し | Hermes Agent kanban | ボードの DB | ワーカーは `kanban_complete` / `kanban_request_review` / `kanban_block` のどれか 1 つで終わる。レビュー役は `kanban_request_changes` | 呼ばずに終了すると crashed / gave_up / timed_out。`consecutive_failures` でタスクを自動で block |
| frontmatter つき Markdown | gh-aw、Symphony `WORKFLOW.md` | Actions の run / tracker | GitHub のイベント | gh-aw は書き込みをすべて `safe-outputs` に通し、`max` を付ける |
| YAML / TOML の段階 | spec-kit workflows、Gas Town formulas | run ごとの状態ディレクトリ | 段階の完了 | `type: gate`(`on_reject: retry`)、`type: while` + `max_iterations` |
| スクリプト | Claude Code Workflows、T3 Code Workflows | スクリプトの変数 | コード | Claude Code は `agent()` 1,000 回まで。T3 は `ask()` が人の関門 |
| coordinator のプロンプト | Gas Town Mayor、Claude Code agent teams、Paradev の orchestrate skill、OpenChamber Leads | タスクファイル / beads | coordinator の判断 | hook が終了コードで段階を止める |
| 人が動かす Markdown のタスク | Backlog.md、BMAD | repo のファイル | 人 | 手動の確認 |

- Symphony の作者は「treating agents as rigid nodes in a state machine doesn't work well」と書き、目標を渡す形に寄せた。
- Sortie の作者は、1 つのエージェントが誤ったテスト修正を繰り返して約 40 ドルを使った経験から `max_sessions`・`max_turns`・`max_budget_usd` を入れた。

### 2.3 レビュー

- 新しいコンテキストでレビューし、指摘を実装側に戻し、回数に上限を置く形が共通である: Factory の validator(実装前に書いた validation contract と、ワーカーの軌跡を受け取る)、Hermes の `request_changes`、Bugbot Autofix(PR あたり 3 回まで)、Parallel Code の「Run review」→「Rework」、spec-kit の `max_iterations`。
- Parallel Code は、レビュー・PR の文面・Q&A 用のモデルを設定で別に決める(「so the task's agent never rates its own work」)。
- Factory の 1 つの mission の実測(ベンダーの発表): milestone は 2〜4 回で収束、feature の 34% が修正、validation が実行時間の 37%。

実測:

| 出典 | 内容 |
| --- | --- |
| arXiv 2607.21656(2026-07) | 116 件、レビューは 1 回でテスト実行なし。Claude が Codex の草稿をレビュー: 71.6% → 89.7%。Codex が自分の草稿をレビュー: → 84.5%。Codex が Claude の草稿をレビュー: 91.4% → 82.8%。Claude が自分の草稿をレビュー: 変化なし |
| arXiv 2610.01471(2026-10) | 30 件・仕込んだ誤り 150 個。新しいセッションの同一モデルと別モデルの間に F1 の有意差なし。同一 1 回 + 別モデル 1 回は 56.7% を検出、同一 2 回は 42.7%(p=.006) |
| arXiv 2603.04582(2026-03) | 監視役は、対象を自分の前のターンの行動として示されると、誤りや危険な行動を過小に報告する |
| arXiv 2605.07073(TeamBench) | verifier が、採点器で不合格の提出の 49% を承認した。verifier を外すと平均の部分点が上がった |
| arXiv 2604.03196(MSR 2026) | review agent だけがレビューした PR の merge 率は 45.2%、人だけのレビューは 68.4% |

二次資料: レビューと修正の往復に上限を置かなかった会社で、PR あたり平均 10.8 回、最大 56 回。

### 2.4 取り込み

- 独立系でもベンダーでも、既定では merge を人か branch protection に残している。
- CI の失敗・レビューコメント・conflict をエージェントに戻す往復は広く共通である: T3 Code「Watch / babysit a PR」、Parallel Code「Babysit」、Sculptor CI Babysitter(「never merges or closes a PR itself」)、Kilo「Fix with Kilo」、Cursor、GitHub Agent Merge、Devin Autofix、Kiro「Fix until clean」。
- レビュー役の承認を必須承認に数えられる設定が 2026 年に出た。どれも既定で off か opt-in である: GitHub Copilot code review(GA 2026-10-28)、Devin Autoapprover、Claude Approvals、Cursor の Approval agent、JetBrains Air Teams。
- **Gas Town Refinery**: ワーカーは main に push しない。`gt done` が merge request を作り、Refinery がまとめてゲートのコマンド(`test_command`・`lint_command`・`build_command` など)を通し、失敗時は二分探索で切り分ける。`on_conflict: assign_back|auto_rebase`。remote も PR も CI も無しで動くかは未確認。
- **Zed Delta**(2026-09-16、blog のみ): PR の代わりに thread 上でレビューして land する。
- ゲートつきでローカルの main に自動で取り込む仕組みを文書にしているのは、見つかった範囲では Gas Town の Refinery だけである。
- Gas Town の作者は 2026-08-04 に「Gas Town fell apart at the seams with Opus 4.7」「I only ever wound up using it to build itself.」と書いた。同じ org が Gas City を出している。

### 2.5 複数エージェント化そのものへの批判

- arXiv 2512.08296(v3、2026-04): 単一エージェントの基準が高いと利得が減る。順次の計画では −70%。
- Anthropic の docs: agent teams は「use significantly more tokens」で experimental。Workflows は 25 エージェントか 150 万トークンの見込みを超えると警告を出す。
- 入口から取り込みまでを自動化したパイプラインと、人が進めるパイプラインを比べた対照研究は見つからなかった。

## 3. 独立系の ADE と並行エージェント管理ツール

### 3.1 一覧(star とリリースは 2026-12-08 の GitHub API)

| ツール | 形 | ライセンス | star | 最新リリース |
| --- | --- | --- | --- | --- |
| T3 Code(pingdotgg/t3code) | desktop + web + mobile + CLI | MIT | 92.4k | v0.1.14、2026-12-05 |
| herdr(herdrdev/herdr) | TUI | Apache-2.0 | 54.7k | v0.9.5、2026-10-14 |
| cmux(manaflow-ai/cmux) | macOS のターミナル | GPL-3.0 | 29.1k | v0.65.2、2026-10 |
| Vibe Kanban | web UI、カンバン | Apache-2.0 | 28.9k | v0.1.48、2026-12-05 |
| Paseo(getpaseo/paseo) | daemon + desktop + mobile + CLI | Apache-2.0 | 27.4k | v0.20.1、2026-12-07 |
| Happy(slopus/happy) | mobile + CLI + desktop | MIT | 25.0k | cli-1.2.8、2026-12-07 |
| Gas Town(gastownhall/gastown) | Go CLI + tmux + web | MIT | 19.0k | v1.2.1、2026-06-06 |
| Paradev(旧 Superset) | desktop + cloud + mobile | MIT | 17.3k | desktop-v2.0.15、2026-12-06 |
| OpenChamber | desktop + web + VS Code + mobile(OpenCode 専用) | MIT | 13.6k | v2.9.0、2026-12-05 |
| Claude Squad | Go TUI | AGPL-3.0 | 8.9k | v1.0.20、2026-08-20 |
| Emdash(Classic) | desktop | Apache-2.0 | 6.4k | v1.2.16、2026-12-07 |
| Agent of Empires | Rust TUI + web | MIT | 5.3k | v1.27.0、2026-12-05 |
| Maestro(RunMaestro) | desktop | AGPL-3.0 | 3.7k | v1.0.4、2026-11-21 |
| Nimbalyst(旧 Crystal) | desktop + mobile | MIT | 2.2k | v0.85.2、2026-12-07 |
| Traycer | desktop + mobile | MIT | 1.9k | desktop-v1.5.4、2026-11-13 |
| Parallel Code | desktop + phone web UI | MIT | 1.1k | v6.0.1、2026-12-07 |
| Sculptor(Imbue) | desktop | MIT | 289 | v0.50.0、2026-11-16 |
| Conductor | macOS desktop | 非公開ソース | — | 0.104.0、2026-12-04 |

2026 年の出入り: Terragon は終了(2026-01-16)。Vibe Kanban は運営会社 bloop が閉じてコミュニティ保守(2026-04-10)。Omnara は別製品に転換(2026-09-02)。Superset は Paradev に改名(2026-10-25)。Traycer は IDE 拡張を退役(2026-10-31)。Conductor は Meta に入った(2026-11-04、changelog は見出しだけ)。andyrewlee/awesome-agent-orchestrators は desktop/web を約 180、TUI を約 40 載せている。

調べていないもの: AionUi(34.7k)、cc-haha(15.8k)、worktrunk、supacode、jean、Agor、agent-deck、workmux。

### 3.2 共通している形

1. 1 タスク = 1 worktree + 1 branch + 1 セッション。repo ごとの setup / teardown スクリプトを持つ。herdr と cmux は worktree のコマンドや表示だけを持つ。
2. エージェントとモデルは人がタスクごとに選び、既定値がある。
3. 同じプロンプトを複数のエージェントやモデルに流して比べる: T3 Code、OpenChamber Multi-run / Fusion、Kilo Multi-version、Paradev「Race agents」、Parallel Code「Arena」。
4. エージェントが、ツールの MCP・CLI・socket で別のエージェントを起動して待つ。結果は親に戻る。
   - T3 Code `delegate_task`(v0.1.0、2026-10-15): 「an agent can start child agents on any provider or model and wait for their results」。親は「wakes up when they finish, with results batched together」。「Agents can't approve their own permission requests.」
   - herdr: `agent prompt --wait`、`agent wait`。skill として配る。
   - Agent of Empires: MCP の `create_session`・`send_to_parent`・`wait_for`。
   - Paseo: 起動した側に、ワーカーの終了が通知される。
   - Vibe Kanban: MCP の `start_workspace`。issue の作成と関連づけ(blocking、related)もできる。
   - Traycer: 子エージェントを木で表示する。メッセージは inbox に入り、24 時間で失効する。
   - Paradev: `paradev:orchestrate` skill。ワーカーのターミナルを読んで done / blocked を待つ。
5. diff の行コメントを、実装したエージェントに送り返す: Conductor、Vibe Kanban、Paradev、Parallel Code、Maestro、Kilo、T3 Code。
6. アプリから PR を作り、題と本文を AI が書く。
7. 状態は working / needs input / done / idle。hook かターミナルの内容から判定する。
8. スマートフォンへの push(承認が要る、終わった)。
9. アーカイブで worktree を消す。PR の merge を契機にするものが多い。

### 3.3 分かれている形

- 形態: ターミナルを所有するだけで何も包まないもの(herdr、cmux、Claude Squad、Agent of Empires)。エージェントの TUI をペインで動かす ADE(Paradev、Emdash、Parallel Code、Conductor)。エージェントのプロトコルや SDK の上でチャットを描き直すもの(T3 Code、OpenChamber、Happy の自前ランタイム)。
- 入口: 自由なプロンプト(全ツール)。カンバンや tracker ファイル(Vibe Kanban、Parallel Code `KANBAN.md`、Nimbalyst、Gas Town beads)。issue の一覧(Paradev、Emdash、Conductor、OpenChamber、T3 Code)。イベントでの起動(Paseo Hub の `.paseo/triggers/`、Paradev Automations、Emdash cron、Agent of Empires の suggestion)。
- 階層: 親子だけのもの(多数)。人に届く前に質問を coordinator が受けるもの(OpenChamber Leads「Questions from its sessions go to the lead, not to you」、Happy の owned areas、Gas Town の Mayor / Witness / Deacon)。
- merge: 人が GitHub で(Vibe Kanban、Claude Squad、Emdash)。人がアプリで(Paradev、Nimbalyst、Conductor、Parallel Code「Finish」)。auto-merge を許す(T3 Code、Paseo、Kilo)。自律のキュー(Gas Town Refinery)。
- 一覧の分け方の例: T3 Code は Working / Active / Settled / Snoozed。Parallel Code は Needs you / Stopped / Working / In pull request で、`Ctrl+Tab` で次の待ちに移る。

## 4. ベンダー製品

### 4.1 2026 年の改名と統廃合

- Cursor は SpaceX に買収され(2026-08-14)、「Grok Build」になった(改名日は二次資料)。
- Codex app は ChatGPT desktop app に統合された(2026-07-09)。
- Copilot coding agent は「Copilot cloud agent」に改名された。既定の実行先は cloud sandbox(2026-10-28)。
- Jules は 2026-12-31 に終了する。Antigravity 2.0(2026-05-19)は単独の desktop app と CLI になった。
- Windsurf は「Devin Desktop」に改名された(2026-06-02)。
- Warp は Oz(2026-02-10)の後に Factories(2026-08-18)を出した。

### 4.2 比較

| 製品 | モデルの選択 | 委任 | レビューと取り込み |
| --- | --- | --- | --- |
| Cursor(Grok Build) | Cursor Router + subagent 定義の `model`(既定は inherit) | subagent、Projects の coordinator(「doesn't write code itself but directs other agents」) | Bugbot + Autofix(3 回まで)、低リスクの PR を承認する Approval agent |
| OpenAI Codex | 人が選ぶ。router は文書にない。agent の TOML に `model` | subagent。結果は「waits until all requested results are available, then returns a consolidated response」 | `@codex review`(P0 / P1 のみ)。PR の作成と merge は人 |
| Claude Code | 人が選ぶ + 定義。優先は、呼び出しごと → 定義 → 環境変数 → 親。router は文書にない | subagent(深さ 3)、agent teams(相互に通信)、workflows(16 並行) | Code Review は「doesn't approve or block」。Claude Approvals は設定すれば bot の承認 |
| GitHub | Auto + custom agent の `model` | `/fleet`(worker 同士は「can't talk to each other directly」) | Copilot code review の承認が required approval に数えられる(既定は off) |
| Antigravity | 人が選ぶ + Orchestrator(固定の 2 役割)+ 定義の tier | subagent(深さ 10、相互に通信)、`/swarm`(worker 2〜4 体ごとに verifier) | 計画と diff の承認、人が commit |
| Zed | 人が選ぶ。`subagent_model`、spawn ごとの `model`(1.22) | `spawn_agent` | hunk 単位の承認。Delta は thread 上で land |
| Warp | `auto-*` + Factories の役割別 model | 1 段。agent ID 宛ての inbox | 人の停止点は spec の承認・質問・merge |
| JetBrains Air / Junie | 人が選ぶか preset。Junie の subagent は既定で安い tier を自動で選ぶ | Junie subagent | Air Teams の review automation が Approve / Request changes を出す。merge は人 |
| Kiro | cascade(上向きのみ)。autonomous mode では人は選べない | subagent(description で自動選択) | Kiro reviewer「Fix until clean」。merge は人 |
| Devin | 人が選ぶ + Adaptive + Fusion(lead と sidekick) | managed Devins(子が終わると「the coordinator is woken automatically」) | Devin Review、Autofix、Autoapprover |
| Factory | Factory Router(上向きに昇格)+ Missions の役割別 model | Task tool(深さ 1)、Missions | Droid Review の check と fix_mode |
| Linear | workspace の既定 + 単純なタスクを速いモデルへ | なし | Diffs でレビューし、Linear から merge |

### 4.3 共通している形

1. 一覧を「要対応 / 作業中 / 完了」で束ねる: Claude Code の agent view(Working / Needs input / Idle / Completed / Failed / Stopped)、Devin(Working / Ready / Blocked / Inactive)、Factory(Waiting on you)、JetBrains(Input Required / Unread)、Warp、Kiro。
2. 1 タスク = 1 隔離環境 = 1 branch。local は git worktree、cloud は VM や sandbox。
3. issue tracker の assign で起動する。Linear は assign を `delegate` として扱い、人が assignee に残る。
4. 名前つきの agent 定義(Markdown / TOML + `model`、既定は inherit)。description を見て親が自動で選ぶ。
5. coordinator-worker の委任と、結果の自動の返却。深さは浅い(1 段: Factory、Warp)。
6. review agent と、PR 上の自動修正の往復。
7. 人の関門は merge か approval。
8. mobile からの承認と push。

### 4.4 分かれている形

- エージェント同士の通信: 直接あり(Claude agent teams、Antigravity、Amp、Warp の inbox)。coordinator 経由だけ(GitHub `/fleet`、Factory、Cursor)。
- 子の起動: Devin は既定で承認なし。Warp CLI は承認されるまで起動しない。
- PR という単位: Zed Delta は PR を使わない。Linear は自社の画面から merge する。

## 5. Horizon の現状(HEAD 426abd4a)

サブエージェントがコードを読んだ報告による。まとめた者が自分で確かめたのは、削除コミット 2 件の日付と件名、`docs/roadmap.md:53-67` である。

- **ボード**: イベントログ(`events.jsonl`)と CLI(`horizon board ...`)と MCP ツール(`board_read` / `board_update` / `board_comment`)がある。書き込みに反応する仕組みはない。board organizer と自動配送は 7fedfb42(2026-11-26)で、ボードの task / reviewer セッションは f022d4c2(2026-11-28)で削除された。
  - `Item`(`crates/horizon-board/src/model.rs:15-30`)は `status`(自由文字列)・`is_closed`・`rank`・`parent`・`depends_on`・`comments`・`session_id`・`review_session_id` を持つ。
  - セッションを結び付ける `Request::BindSession` を呼ぶのはテストだけである。
- **セッション間**: `horizon send` / `approve` / `deny` / `cancel-turn` / `set-model` / `set-effort` は送りっぱなしで、相手の返答は戻らない(`crates/horizon-cli/src/commands.rs:121-156`)。別のセッションの発言を読む CLI はない。イベントの購読は v2 に先送りされている(`docs/cli-control-plane-design.md:38-42`)。
  - 拡張同士には `horizon-ext:agent/sessions`(`plugins/agent/wit/sessions.wit`、`start`・`resume`・`prompt`・`messages()`・`approve`・`deny`・`cancel`・`set-option`)がある。使っているのは wiki だけである。
- **`task` / `task_stop`**(`agent/src/acp/tasks.rs`): ロールは `explore` と `general`。同時 6 件、ネストなし。子は親の model・effort・設定を引き継ぎ、親と同じ作業場所で動く。子の最後の発言が `<task_result id status="completed|failed|lost">` として親に届き、親が idle なら新しいターンが始まる。子への追加の指示と、終わった子への続きの依頼はない(`docs/agent-oikit-runtime-design.md:229`)。
- **親子関係**: `WorkspaceSession::parent_session_id` の欄はあるが、設定する経路がない。
- **worktree**: エージェント自身が `worktree_enter` ツールで作る(`agent/src/tools/worktree.rs`、`<toplevel>/.horizon/worktrees/<8-hex>`、ブランチは `horizon/<name>`)。shell は worktree を作らない。terminate の際、変更のない worktree は消し、コミットのあるブランチは残す。
- **通知**: エージェントのセッションは、タブの印とセッション一覧の並び順で知らせる。デスクトップ通知はターミナルのプログラム(OSC 9/777)からだけ出る。
- **roadmap**(`docs/roadmap.md:53-58`): 「Not started, each needing a consultation with the owner first」として「Inter-agent messaging: sessions addressing sessions.」と「A session-attention surface … and sends that do not interrupt a turn, designed together with the notification path.」が載っている。
- **現状とずれている文書**: `.horizon/skills/board-integration/SKILL.md` は board-driven task sessions を説明している。`docs/agent-sessions-on-demand-design.md:76-84` は削除済みの `src/workspace/board_consult.rs` を説明している。

## 6. classifier の実装(VS Code、OpenChamber、ほか)

サブエージェントが `raw.githubusercontent.com` の `main` のファイルと docs ページを WebFetch で読んだ報告による。clone もコード検索もしていない。プロンプトの引用は 120 文字以下の断片をつないだもので、バイト単位の照合はしていない。`microsoft/vscode` のコミット SHA は取れていない。`openchamber/openchamber` の tree SHA は 4c76ed552de8bb590c0cf5183e5321f25a3f9928。

`microsoft/vscode-copilot-chat` は 2026-05-20 に archive され、コードは `microsoft/vscode` の `extensions/copilot/` にある。VS Code には別々の仕組みが 3 つある: Auto、Model routers、Copilot Fusion(非公開、未調査)。

### 6.1 VS Code の Auto: 判定はサーバー側で非公開

読んだファイル: `extensions/copilot/src/platform/endpoint/node/autoV2Fetcher.ts`、`automodeService.ts`、`../common/autoModeTiers.ts`。

- クライアントは `POST /auto` を 1 回呼ぶ。body は `prompt`(利用者の文面か `/command`)、`has_image`、`tier`、`multi_turn`。履歴・repo・diff・ツール一覧は送らない。timeout は 5000 ms、再試行なし。
- 応答は `selected_model`、`session_token`、`expires_at`、`discounted_costs`、`hydra_scores`。`hydra_scores` の 4 つのキーは `reasoning`・`code_gen`・`debugging`・`tool_use` で、telemetry にだけ送られる。サーバーの classifier のモデル、プロンプト、点数からモデルへの対応は見えない。
- tier は `efficiency` / `balance`(既定)/ `intelligence` / `fast`(inline chat の既定で、picker には出ない)。
- 選んだ endpoint は会話ごとに cache する。`/auto` を呼び直すのは、cache に無いとき、`invalidateRouterCache` が立てた再評価(compaction が例に挙がっている)、tier の変更、session token の期限が 5 分以内、画像が来て cache のモデルが vision 非対応、の場合だけである。
- `/auto` が失敗したら、会話の最後の endpoint が使えればそれを使い、無ければ例外にする。
- 評価は公開されていない。

### 6.2 VS Code の Model routers(preview、Insiders): 全部読める

ファイルは `src/vs/platform/agentHost/` の `node/copilot/copilotModelRouter.ts`、`copilotModelRouterPicker.ts`、`copilotModelRouterDecision.ts`、`common/agentDecisions.ts`、`common/modelRouter.ts`、`common/modelRouterConfig.ts`、`common/modelRouterSituation.ts`。設定は `chat.copilot.modelRouter.enabled` と `chat.copilot.modelRouter.decisionModel`。

**classifier**: Copilot SDK の `decisions.ask` で呼ぶ decision model。既定は `gpt-6-luna-decisions`。質問の種類は `boolean`、`choice`(選択肢ごとに `{value, description}`)、`score`(段階ごとに `{label, description}`)。回答は `confidence`、選択肢ごとの `probabilities`、`tied` を持つか、`refused` である。routing の timeout は 5000 ms。

**質問は 3 つ**:

- `model`(choice): 選択肢は route で、それぞれ id・name・`when`。並び順は `hash(text) % n` で回し、位置の偏りを打ち消す。
  > "Pick the model the user would want for this request, going by the routes they wrote for when to use each model. Follow the routes over your own view of the models."
- `carriesOn`(choice、2 ターン目以降): 選択肢は、前のターンの route と `new-work`。最新のメッセージが、前のどのターンの続きかを問う。
- `effort`(score): Low「a trivial lookup, mechanical edit, or simple explanation.」、Medium「a well-specified, multi-step task in a familiar area.」、High「complex reasoning or difficult coding; ambiguous, multi-file, or earlier attempts failed.」。Extra high と Max は route が求めたときだけ。

共通の前置き:

> "The request goes to an AI coding agent that works in the user's repositories with tools: it can read files, run commands and edit code. Judge the work the request needs to be done well, not how short the message is: a short message can start a long investigation."

**decision model に渡すもの**:

- 1 ターン目: `'A user sent this message to an AI coding agent:\n\n' + prompt` と状況の行。
- 2 ターン目以降: JSON。`request`、`situation`、`currentEffort`、`recentTurns`(最大 4、それぞれプロンプト・最後の返答・走った route)、ターン数、前のターンの状態、`lastTurnToolCalls`、`lastTurnFailedToolCalls`。現在の route は、点数を引き寄せないように送らない。
- 状況の事実(内容は送らない): 添付の種類と数、選択行数、Plan mode、custom agent の名前、workspace フォルダの basename と `owner/repo`、未コミットのファイル数(10 以上のときだけ。少ない数は「made the decision read a quick question as larger work」)、ブランチに open の PR があること。
- サイズ: プロンプト 32 KiB、各ターン 8 KiB、全体 200 KiB。超えたら古いターン、状況、プロンプトの半分の順に落とす。

**閾値**:

- 新しい選択は `confidence >= 0.4` のときだけ採る。それ未満か失敗なら、router の最初の route を使う。
- 2 ターン目以降は順に: `carriesOn` の確率が 0.5 以上ならその route にとどまるか戻る。選択が無いか現在の route と同じなら変えない。選択の確率が 0.4 未満なら変えない。それ以外は切り替える。同点は選択なしとして扱う。
- effort は、点数が現在の段階から 0.75 以上離れたときだけ変える。route に固定の `effort` があればそれが勝つ。

**切り替えの頻度**: 既定は `switching: first-turn` で、最初のメッセージが会話全体の route を決める。`switching: auto` では毎ターン判定する。短い継続(`ok`、`yes`、`continue`、`go ahead`、`do it` など)は正規表現で拾い、decision model に送らない。docs は「Switching models resets the prompt cache and can increase AI credit usage.」と書く。

**設定の形**: `~/.agents/model-routers/<name>.model-router.yaml`

- 先頭: `version: 1`、`name`、`display-name`、`description`、`effort: auto|off|<level>`、`context-size: default|long`、`switching`、`guidance`(routing にだけ効く)、`routes`(1〜10)。
- route: `name`、`model`(id、`opus` のような family、`[opus, sonnet]` のような優先順)、`when`、`effort`、`context-size`、`guidance`(その route のエージェントに渡す)。
- 組み込みの `/model-router` skill が、このファイルを書いて検査する。

**表示**: モデルか effort が変わったときだけ、返答の上に route・モデル・effort の行を出す。route ごとの確率の棒、理由、送った事実を見られる。

**評価**: 公開されていない。PR #348753 に「Replayed routing decisions showed overall accuracy unchanged」とあり、非公開の再生用データがあることがうかがえる。

**issue**: microsoft/vscode#326554(Auto が、明示的に選んだ BYOK モデルを上書きした)。#346522(会話の途中のモデル切り替えで履歴が壊れた)。router の追跡 issue は #349730。

### 6.3 OpenChamber Auto

docs: `packages/docs/content/docs/auto-model-routing.mdx`、`classification-providers.mdx`。ソース: `packages/web/server/lib/routing/`(`defaults.ts`、`jev.ts`、`history.ts`、`cache.ts`、`runtime.ts`、`classifier.ts`、`store.ts`)。

**classifier**: TypeSafe の decision model「Jev」への HTTP 呼び出しで、System One のプロトコルを使う。Jev は文章ではなく判定を返す。既定は off(会話の抜粋を送るため opt-in)。

**要求と応答**:

```
POST {model, state:{history, request},
      questions:{category:{type:'choice', instructions: ROUTING_INSTRUCTIONS,
                           criteria:{<id>: <description>}}}}
→ answers.category = {choice, confidence}
```

`ROUTING_INSTRUCTIONS`:

> "Pick the task category that best describes this coding request, judging the reasoning it demands rather than the length of the reply it asks for.
> A request that wants a one-line answer to a hard debugging or design question is still hard; a long but mechanical edit is still trivial.
> The thing to classify is `request`, the latest user message. Read `history` (earlier conversation, oldest first) only to understand what `request` refers to, then judge the reasoning `request` itself demands. Do not let the difficulty of work already done in `history` raise or lower the category.
> A bare approval such as "go", "yes", "approve", or "do it" authorises the work just described in history: classify it as the category that work demands, not as trivial."

**組み込みのカテゴリ**(説明がそのまま criteria になる):

- `trivial`: "Trivial, mechanical, or purely factual work: rename a symbol, fix a typo, reformat, add a comment, answer a short factual question about a known file, run one obvious command and report the output. Not for anything requiring design judgement or multi-file reasoning."
- `research`: "Read and explain existing code or behaviour without changing it: explain how a module works, find where something is implemented, summarise what a change does. Not for requests that ask for edits or a plan."
- `implement`: "Ordinary engineering with a clear, bounded shape: implement a well-specified function, endpoint, or component; write or fix tests for existing behaviour; a localised bug fix where the cause is already understood. Not for open-ended architecture, subtle concurrency, or unknown-cause debugging."
- `hard`: "Hard reasoning, ambiguity, planning, or high blast radius: debug a failure whose cause is unknown, plan or design a change across several modules, security, auth, concurrency, data-migration, or money-handling logic. Not for work a competent mid-level engineer would finish without thinking hard."

**Jev に渡すもの**: `request`(利用者の文面、画像があれば「画像を添付した」という事実)。`history` は直近 3 ターンで、利用者の文面は先頭 600 文字、返答は先頭 300 と末尾 300 文字。repo・diff・ツール一覧は送らない。

**設定**: カテゴリごとに、名前、説明、Model(空なら fallback)、Thinking(`off|low|medium|high`)、Agent(空なら composer の agent のまま)。カテゴリは追加・編集・無効化でき、2 つ以上を有効にする。

**実行**: Auto の印が付いたセッションの送信のたびに判定し、`session.switchModel` と `switchAgent` で適用する。

**prompt cache**(`cache.ts`、`preserveCache` の既定は true): 順序は trivial < research < implement < hard。直前の返答を書いたモデルのカテゴリより低い組み込みカテゴリが選ばれ、cache が温かい見込みなら、高い側のまま走らせる。温かいの基準は、最後の返答から 5 分以内。上向きの移動は止めない。

**fallback**: confidence が 0.6 未満、エラー、4000 ms の超過(再試行なし)、未知のカテゴリ、カテゴリにモデルが無い場合は fallback のモデルを使う。

**評価**: routing については無い。0.6 の較正の根拠は書かれていない。

**issue**: #7983(open。文章を書く依頼が trivial に分類された。「make it shorter」のような追いかけの依頼が trivial に分類し直される。classifier の上に規則の下限を置く提案が PR #7984)。#4741(画像が classifier から見えていなかった)。#4149(カテゴリの agent が未設定でも agent が切り替わった)。

### 6.4 そのほか

- **Kilo Code Auto Model**: tier の解決は Kilo の gateway のサーバー側で、非公開。「Efficient」tier は、classifier がタスクの種類を付け、モデルごとの「タスクの種類別の成功率と費用」の表を引く。表は KiloBench(決定的な合否)から作る(kilo.ai/docs/code-with-ai/agents/auto-model、blog 2026-09-18)。
- **LiteLLM `auto_router/complexity_router`**: classifier は System One の decision model(`jev`、`laya`、`bespoke`、`databricks`)か LLM の judge。tier は `SIMPLE/MEDIUM/COMPLEX/REASONING`。`timeout_ms` 3000、circuit breaker、`classifier_context_window_size` は直前の利用者ターン 3 つ・8,000 文字まで(docs.litellm.ai/docs/auto_router/decision_classifiers)。
- RouteLLM と NotDiamond は未調査。

### 6.5 共通点

- VS Code の Model routers、OpenChamber、LiteLLM は、どれも decision model への `choice` の質問として分類を実装している。選択肢の説明文を利用者が書き、それが分類の指示になる。
- どれも「メッセージの短さではなく、必要な仕事で判定する」とプロンプトに書いている。短い承認や追いかけの依頼の扱いは、それぞれ別の手当てをしている(VS Code は `carriesOn` の質問と正規表現、OpenChamber は指示文と cache の保持)。
- 確信度の閾値と timeout を持ち、下回ったら既定の route や fallback のモデルを使う(VS Code 0.4 / 5000 ms、OpenChamber 0.6 / 4000 ms)。
- 判定を公開データで評価・較正しているものは無い。成績の表から引くのは Kilo だけで、その表も非公開である。

### 6.6 Horizon の対応する部品

`agent/src/decision.rs` に、System One の wire で decision model を呼ぶ実装がある(`config.toml` の `decision_model`、provider の `decision_url`)。質問の種類は `Choice`(`instructions` と `criteria`、回答は `choice` と `probabilities`)と `Noul`。現在これを使っているのは approval の judge と turn-continuation の検査である。

## 7. 既存の標準と仕様

サブエージェントが仕様の本文と公式の docs を読んだ報告による(2026-12-08)。omg.org は取得できず、CMMN と SCXML の版と日付は記憶による。

### 7.1 タスクのオブジェクトを持つプロトコル

**A2A(Agent2Agent)** v1.0.0(https://a2a-protocol.org/latest/specification/ )。IBM の ACP は 2025-08 に A2A に合流し、A2A は 2026-08 に Agentic AI Foundation(AAIF)に移った。

- TaskState: 進行中は `SUBMITTED`・`WORKING`。終了は `COMPLETED`・`FAILED`・`CANCELED`・`REJECTED`。中断は `INPUT_REQUIRED`・`AUTH_REQUIRED`。
- 遷移の表は仕様にない。終了したタスクは新しいメッセージを拒む。ブロックする `SendMessage` は、終了か中断の状態で戻る。
- `INPUT_REQUIRED` からは、同じ `taskId` と `contextId` で新しい Message を送って再開する。
- Message(`role` は USER / AGENT、`parts`、`referenceTaskIds`)、Artifact(出力)、push 通知(webhook)を定める。

**MCP の tasks**: 2025-11-25 に core に実験的に入り(SEP-1686)、SEP-2663(2026-04-27)で公式の拡張 `io.modelcontextprotocol/tasks` に移った。

- タスクになれるのは `tools/call` だけで、サーバーが要求ごとに決める。
- `status` は `working | input_required | completed | cancelled | failed`。結果は poll する。
- `input_required` では、`tasks/get` が `inputRequests` を返し、クライアントが `tasks/update { inputResponses }` で答える。

**ACP(Agent Client Protocol)** v2 は 2026-11-20 に Preview。

- タスクのオブジェクトはない。
- subagent を定める(https://agentclientprotocol.com/protocol/v2/subagents )。subagent を作るのは Agent だけで、クライアントには `subagent_update` で知らされる子セッションとして見える。クライアントは子に prompt・resume・close ができず、cancel だけができる。子の結果は `state_update`(`running`・`idle`・`requires_action` など)と `stopReason` で届き、`idle` は成功の合図ではないと明記されている。
- 実装の異なるエージェント同士の間は定めていない。

**そのほか**: IETF の agentproto BoF(2026-07-23)は WG の設立を支持したが、最初の scope は否決された。タスクのライフサイクルと委任は scope に明記されていない。

### 7.2 フローの定義の仕様

| 仕様 | 内容 |
| --- | --- |
| BPMN 2.0 | 順序の線、条件つきの線、gateway、user task、ad-hoc sub-process。Camunda 8 の agentic orchestration は、ad-hoc sub-process の中で AI Agent を走らせる |
| CMMN 1.1 | Stage、Milestone、Sentry(entry / exit criterion)、discretionary item、HumanTask。Flowable は開発を続けている(8.0.0)。Camunda 8 には CMMN がない |
| Oracle Open Agent Spec | Start / End のノードと `ControlFlowEdge` のグラフ。`BranchingNode`、`InputMessageNode`(入力待ち)、`Swarm`、`ManagerWorkers`、`A2AAgent`。LangGraph・CrewAI・AutoGen などへの adapter |
| CNCF Serverless Workflow(CNCF の一覧では Open Workflow Specification) | 汎用の DSL。v1.1.0 |
| Amazon States Language | Pass / Task / Choice / Wait / Succeed / Fail / Parallel / Map。人の承認の構文は仕様にない |
| Microsoft Agent Framework の declarative workflows | YAML。`If`・`Foreach`・`GotoAction`・`InvokeAzureAgent`・`Question`・`RequestExternalInput`。1 社の形式 |
| OpenAI Symphony SPEC.md(Draft v1) | `WORKFLOW.md` は YAML の front matter とプロンプトの本文。エージェントが結果を宣言する欄はなく、エージェントが tracker の状態を動かす |
| gh-aw | front matter つき Markdown。結果に近い safe output は `noop`・`report-missing-tool`・`report_incomplete`・`request-continuation`。質問の型はない |
| Agent Skills(`SKILL.md`)、AGENTS.md | どちらも AAIF の下にある。段階やライフサイクルは定めない |

**CMMN での条件の書き方。**「最新の revision に対して Review と Gate が通ったときだけ Ready に達する」は、Milestone `Ready` の entry criterion(Sentry)として書く。Sentry は 2 つの `onPart`(Review の `complete`、Gate の `complete`)と、case file のデータに対する `ifPart`(`review.verdict=='pass' && review.revision==head.revision && …`)を持つ。onPart はすべて起きている必要があり、ifPart は真である必要がある。CMMN のライフサイクルには「通った」という事象も revision の概念もないので、どちらも case file のデータに置く。一度達した Milestone は取り消せない。先に起きた `complete` を、ifPart が後から真になったときまで覚えているかは処理系によって違う(Flowable は「On event」と「Event deferred」を切り替えられる)。

### 7.3 decision model の wire

System One は TypeSafe が定義した `POST /v1/systemone` である。質問の型は `noul`・`choice`・`score`・`box`。標準化団体の仕様ではない。Spring AI の docs は「Laya, llmman and Ollama serve it too」と書き、LiteLLM も使う。VS Code の `decisions.ask`(Copilot SDK)が System One を使っているかは確認できなかった。

### 7.4 コーディングエージェントのツールでの採用

- A2A: Gemini CLI が remote subagent に使う。Claude Code と Codex の docs には A2A の記述がない。Cursor・Orca・T3 Code・Paseo・Gas Town・Hermes での利用は見つからなかった。
- MCP tasks: Claude Code が、時間のかかる `tools/call` のクライアントとして実装している。エージェント同士の連携に使っている例は見つからなかった。
- ACP: Copilot CLI・Cursor・Gemini CLI・goose・Junie・Kiro・OpenCode・Hermes が直接話す。Codex と Claude は adapter 経由。クライアントは Zed・JetBrains・T3 Code。
- 独自の仕組み: Orca(CLI)、Paseo(daemon と MCP のツール)、Gas Town(`gt done --status COMPLETED|ESCALATED|DEFERRED`)、Hermes(`async_delegation`)。

1 社の API が定める状態:

| API | 状態 |
| --- | --- |
| Linear Agent Session | `pending`・`active`・`error`・`awaitingInput`・`complete`・`stale` |
| GitHub agent tasks REST API(2026-03-10、preview) | `queued`・`in_progress`・`completed`・`failed`・`idle`・`waiting_for_user`・`timed_out`・`cancelled` |
| Cursor Cloud Agents API v1 | run: `CREATING`・`RUNNING`・`WAITING_FOR_BACKGROUND_WORK`・`FINISHED`・`ERROR`・`CANCELLED`・`EXPIRED` |

### 7.5 部分ごとのまとめ

| 部分 | 標準の状況 |
| --- | --- |
| タスクの記録と状態 | 標準はある(A2A の Task、MCP tasks)。コーディングエージェントの連携には使われておらず、ツールごとに独自の列挙である |
| ワーカーの完了と質問 | 標準はある(A2A `INPUT_REQUIRED`、MCP `input_required`、ACP の `stopReason` と elicitation)。使われているのは ACP のものだけで、それもエディタとエージェントの間である。慣習は、結果を宣言するコマンドやツール |
| エージェントの起動と委任 | ACP v2 の subagent はエージェントの内側のもので、クライアントは見るだけである。A2A の委任は Gemini CLI だけ。慣習は CLI か MCP のツール |
| フローの定義 | 標準はある(BPMN、CMMN、ASL、Serverless Workflow、Agent Spec)。この分野では使われていない |
| モデルの選択 | 標準はない。慣習は System One の wire |
| 人の関門 | この分野の標準はない。慣習は tracker の状態、Linear の `elicitation`、GitHub の `waiting_for_user` |
