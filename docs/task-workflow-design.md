# タスクとワークフロー

Status: 草案、相談中(2026-12-08)。何も作っていない。

タスクを 1 つ進めるのに人が繰り返している手順(エージェントを選ぶ、指示する、止まったら答える、レビューする、直させる、ゲートを通す)を、Horizon の上のワークフローにする。人の手に残るのは、タスクを始める合図、相談への回答、取り込みである。

他ツールと標準の調査、この形に至った材料は [research/agent-orchestration-tools-2026-12-08.md](research/agent-orchestration-tools-2026-12-08.md) にある。

## 全体の形

登場するものは 5 つである。

- **タスクの記録**: Horizon が持つ。タスク、起動、判定、質問を記録し、宛先に届ける。
- **フローの定義**: 段階の集まりと、タスクを取り込み待ちにする条件。
- **coordinator**: エージェントのセッション。タスクの記録のツールを呼び、どの段階をいつ始めるかを決めてタスクを進める。
- **ワーカー**: Horizon が段階のために起こすエージェントのセッション。実装役もレビュー役もこれである。タスクの記録のツールは持たない。
- **人**: タスクを始め、相談に答え、取り込む。

判定するものは 3 つあり、どれも decision model への質問である(`agent/src/decision.rs` の wire)。

| 判定 | いつ | 質問 |
| --- | --- | --- |
| 選択 | 段階を始めるとき | どのハーネスとモデルで起こすか(`choice`) |
| 終わり方 | ワーカーのターンが終わったとき | 段階のどの終わり方に当たるか(`choice`) |
| 条件 | 取り込み待ちかを決めるとき | 文章で書いた条件が成り立つか(`noul`) |

coordinator とワーカーは、自分の仕事の結果を自分で宣言しない。段階がどう終わったかと、タスクが取り込み待ちかは、Horizon が判定して記録する。

## フローの定義

```toml
[flows.implement]

[flows.implement.steps.build]
instructions = "タスクを実装し、コミットする。判断が要る点に当たったら、進めずに質問する。"
[flows.implement.steps.build.ends]
done = "依頼された変更を終えてコミットした、と報告している。"

[flows.implement.steps.review]
instructions = "ブランチの差分を、タスクの依頼に照らしてレビューする。"
tools = "read-only"
rounds = 3
[flows.implement.steps.review.ends]
pass = "直すべき指摘はない、と報告している。"
findings = "直すべき指摘を挙げている。"

[flows.implement.steps.gate]
run = "scripts/gate.sh"

[[flows.implement.ready_when]]
step = "review"
end = "pass"

[[flows.implement.ready_when]]
step = "gate"
end = "ok"

[[flows.implement.ready_when]]
judge = "レビューの指摘のうち直さなかったものには、直さない理由が報告に書かれている。"
```

**段階**が持つもの:

- `instructions`: 起こすセッションの役割の文章。
- `ends`: 終わり方と、それぞれの説明。説明が、終わり方の判定の選択肢になる。
- `tools`: 道具の範囲。`read-only` は、何も変えない道具だけにする。
- `rounds`: 1 つのタスクで、この段階を起こせる回数。
- `route`: route の名指し(任意)。あれば選択の質問をしない。
- `run`: エージェントの代わりに走らせるコマンド。終わり方は終了コードで決まり、`ok` か `failed` である。

**`ready_when`** は、タスクを取り込み待ちにする条件である。すべてが成り立つ必要がある。条件は 2 種類ある。

- `step` と `end`: その段階が、その終わり方で終わっている。
- `judge`: 文章の条件。decision model が、タスクの依頼と、起動の報告を読んで判定する。

定義に段階の順序は書かない。順序は coordinator が決める。Horizon が拒むのは、定義にない段階の起動と、`rounds` を超えた起動である。

## 終わり方の判定

ワーカーのターンが終わると、Horizon は decision model に `choice` の質問をする。

- **選択肢**: 段階の `ends` と、どの段階にも付く 2 つである。
  - `question`: 質問や確認をして、答えを待っている。
  - `unfinished`: 仕事の途中で止まっていて、質問もしていない。
- **渡すもの**: 段階の `instructions`、coordinator が書いた brief、ワーカーの最後の発言、事実(起動の間にブランチの先頭が動いたか、コミットしていない変更が残っているか)。ファイルの内容は渡さない。
- **結果の扱い**:
  - `ends` のどれか: 起動はその終わり方で終わり、coordinator に届く。
  - `question`: 質問として coordinator に届く。coordinator は自分で答えるか、人に上げる。答えは同じセッションへの次の prompt になり、起動は続く。
  - `unfinished`、または確率が閾値に届かない: 判定がつかなかったものとして、確率と一緒に coordinator に届く。coordinator はワーカーに続きを促すか、人に上げる。
- 判定を通さないもの: セッションが失敗で終わった、cancel された、プロセスごと失われた場合は、起動を `failed` として記録する。

判定がつかなかった起動の終わり方を手で決められるのは、人だけである。coordinator は決められない。

判定が読むのはワーカーの報告である。報告が事実に合っているかは判定しない。それを確かめるのは、レビューの段階とコマンドの段階である。

## 取り込み待ち

**起動の結果はコミットに結び付く。** 起動が終わったときのタスクのブランチの先頭を、起動の記録に残す。`ready_when` の条件が数えるのは、いまの先頭と同じコミットで終わった起動だけである。

**取り込み待ちは、記録された状態ではなく、導かれる状態である。** 条件がいまの先頭に対してすべて成り立っている間だけ、タスクは取り込み待ちである。レビューが通った後に修正がコミットされると、レビューとゲートの結果は古いコミットのものになり、取り込み待ちではなくなる。

タスクが取り込み待ちになると、Horizon はそれ以上何もしない。人がブランチを見て取り込む。取り込みと worktree の片付けは、このワークフローの外である。

## タスクの記録

| 記録 | 持つもの |
| --- | --- |
| タスク | 依頼の内容、従うフロー、依存するタスク、worktree とブランチ |
| 起動 | タスクと段階、brief、選ばれた route と確率、セッションの ID、状態、終わり方と確率、終わったときのコミット |
| 質問 | 誰が誰に宛てたか(ワーカーから coordinator、coordinator から人)、本文、回答 |
| 条件の判定 | 条件、コミット、確率 |

起動の状態は、A2A の TaskState と同じ分け方にする。

| 群 | 状態 |
| --- | --- |
| 進行中 | `working` |
| 中断 | `input-required`(質問の答えを待っている、または判定がつかなかった) |
| 終了 | `completed`(終わり方つき)、`failed`、`canceled` |

タスクの状態は起動と質問から導く。走っている起動があれば作業中、人に宛てた質問が開いていれば回答待ち、`ready_when` が成り立てば取り込み待ちである。

**届け方。** 起動の終わり、質問、人の回答は記録に書かれ、coordinator が idle なら、それを新しいターンとして受け取る。走っている最中のターンには割り込まない。人に宛てた質問は、タスクの一覧に回答待ちとして出る。

**保存。** プロジェクトごとのイベントログで、writer は 1 つである。`crates/horizon-board` の保存(`events.jsonl` と、拡張のインスタンスを唯一の writer にする形、`docs/board-as-extension-design.md`)と同じ作りにする。

## coordinator のツール

タスクの記録のツールは MCP サーバー(`horizon mcp task --dir {directory}`)として、coordinator のセッションに付ける。ボードと wiki のサーバーがセッションに付いているのと同じ経路(`src/main.rs` の `mcp_servers`)である。

- タスクと起動を読む。
- タスクを作る(タスクを分ける)。
- 段階を始める。タスク、段階、brief を渡す。
- 起動に送る。質問への答えや、続きの依頼を、その起動のセッションへの次の prompt として送る。
- 人に質問する。

coordinator が持たないもの: 起動の終わり方を決めること、タスクを取り込み待ちにすること、ハーネスとモデルを指定すること。

## エージェントの起動

段階を始めるとき、Horizon は次の順に行う。

1. **ハーネスとモデルを選ぶ。** 下の「選択」による。
2. **作業場所を決める。** タスクの worktree のディレクトリを、セッションの `cwd` にする。タスクの最初の起動では、Horizon が git で worktree とブランチを作る。ハーネスが自分で worktree を作る機能(horizon-agent の `worktree_enter`)には頼らない。
3. **セッションを起こす。** agent 拡張の `horizon-ext:agent/sessions`(`plugins/agent/wit/sessions.wit`)の `start` を使う。段階の `instructions` を渡し、`tools = "read-only"` なら `read-only-tools` を立てる。モデルと effort は `set-option` で設定する。
4. **brief を送る。** coordinator が書いた依頼の文面を `prompt` で送る。

ワーカーには、タスクの記録について何も教えない。普通のセッションとして依頼を受け、終わったら報告し、迷ったら質問する。

`session-start` はいまハーネスを選ぶ欄を持たないので、足す必要がある。

## 選択

ハーネスとモデルは、decision model への `choice` の質問で選ぶ。選択肢は設定の route で、route の `when` の文章が選択肢の説明になる。

```toml
[[routes]]
name = "routine"
agent = "horizon"
model = "deepseek-v4.1-flash"
when = "手順がはっきりしていて、途中で設計の判断がほとんど生じない仕事。"

[[routes]]
name = "judgment"
agent = "horizon"
model = "claude-opus-5-5"
effort = "high"
when = "原因の分からない不具合、複数のクレートにまたがる設計、進め方の判断が何度も生じる仕事。"
```

- decision model に渡すのは、タスクの依頼の内容、段階の `instructions`、coordinator が書いた brief である。
- 確率が閾値に届かない、timeout、decision model が設定されていない場合は、先頭の route を使う。
- 段階が `route` を名指ししていれば、質問をせずにそれを使う。
- 人が後から別の route でやり直したら、それも同じタスクの起動として残る。

## 閾値

選択、終わり方、条件の 3 つの判定は、どれも閾値を持つ。値を決める根拠になるデータはまだない。起動の記録には、判定の確率と、人が後から手で決めた終わり方や選び直した route が残るので、それが閾値を決める材料になる。

## いまあるものとの関係

- **turn-continuation の検査**(`agent/src/continuation.rs`)は、horizon-agent の中で、ターンを続けるべきかを decision model に問う。終わり方の判定の `unfinished` と同じ問いを、セッションの内側でしている。
- **`task` / `task_stop`**(`agent/src/acp/tasks.rs`)は、1 つのセッションの中での子への委任で、そのまま残る。ワーカーが自分の調査を子に任せるのに使える。
- **`parent_session_id`**(`crates/horizon-workspace/src/types/entity.rs`)は、設定する経路がない。セッション同士の関係は、タスクと起動の記録が表す。
- **ボード**(`plugins/board`、`crates/horizon-board`)との関係は未決である(下の 3)。

## 未決

1. **route の設定の細部。** timeout の値、ハーネスごとのモデルの名前の解決(モデルの一覧は、セッションを起こした後に ACP の config option として届く)。
2. **coordinator の位置づけ。** タスクごとに 1 つ起こすか、プロジェクトに 1 つ置くか。coordinator 自身のハーネスとモデルを何で決めるか。タスクが従うフローを誰が選ぶか。
3. **人向けの画面。** タスクの一覧、回答待ち、起動と判定の履歴をどこに出すか。ボードのビューを置き換えるか。通知(`docs/roadmap.md` の session-attention surface)との関係。
4. **費用の上限。** `rounds` のほかに、タスクごとの起動の回数やトークンの上限を持つか。
5. **フローの定義の置き場所。** `config.toml` か、リポジトリのファイルか。
