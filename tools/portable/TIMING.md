# 离线时延 A/B 摘要

`timing.py` 使用 Python 3.11 标准库，只打开命令行显式指定的 JSONL 文件，不扫描目录、不读取设置或凭据、不发送网络请求，也不修改文件。明显的 UNC/设备路径会被拒绝；请选择本机普通文件，避免网络映射盘。不要将设置文件、`.env` 或账户文件作为输入。

```powershell
python -B tools/portable/timing.py --a run-A.jsonl --b run-B.jsonl > timing.csv
python -B tools/portable/timing.py --a A-1.jsonl --a A-2.jsonl --b B-1.jsonl --pooled > timing.csv
python -B tools/portable/timing.py run-1.jsonl run-2.jsonl > timing.csv
```

每份文件独立统计。`run` 是文件序号，顺序固定为全部 `--a`、全部 `--b`、再全部位置参数；各组内按输入顺序排列。程序不打印文件名或路径，请自行保留这个对应关系。位置参数只接受 `start.variant` 中的固定 `A`/`B` 标签，否则为 `unknown`；同一文件出现两种标签则为 `mixed`。显式标签与文件不符时 `variant_label_conflicts=1`。

`--pooled` 在各文件完成请求归并后，额外合并相同 A/B 标签的计数和样本，`scope=variant,run=0`。**不会跨文件按请求 ID 合并**。合并分位数按全部有效样本计算，不是各运行分位数的平均。同一文件若出现新的 `start`，也会开启新的请求 ID 空间；`mixed` 文件不参与 A/B 合并。

## 输出与隐私

CSV 固定列：`scope,run,variant,category,metric,count,min,p50,p95,max,mean,sum`。

- `category=count`：`count` 为事件或请求计数，其余统计列留空。
- `latency_ms`、`bytes`、`items`：`count` 为有效样本数；没有样本时统计列留空，不能解释为零延迟。
- p50/p95 对有序样本按 `(n-1)*p` 线性插值，显示至多 3 位小数。
- 只输出内置列名、内置分类和数字。原文、模型名、地址、路径、请求 ID、异常原文和凭据字段都不输出；错误只返回固定错误分类。
- 无法读取的文件输出 `read_errors=1`，其他输入仍会处理，进程退出码为 1；参数错误为 2。坏 JSON、无效 UTF-8、非对象行、超过 16 MiB 的行分别计数并跳过。空行不产生样本。
- 日志缺失、截断、轮转只提供一部分、跨版本字段不同，都会使样本不完整。本工具不寻找或自动拼接其他分卷；每个输入都当作独立运行，不应把各分卷的请求数直接视为完整运行请求数。

## 各种时延不能混用

结构对应 `src/log.rs`、`src/laps.rs`、`src/wire/mod.rs`、`src/agent.rs` 和 `src/speech_flow.rs`。

| 指标 | 实际含义 |
| --- | --- |
| `agent_prepared_ms` | Agent 发起本次请求到图像编码及主请求准备完的时间；在 HTTP 历史重放序列化之前通知。不是网络上传完成。 |
| `answer_total_ms` | `answered.ms`，包含本机编码等处理到回答终态的时间。 |
| `answer_encoded_ms` | 回答附带的本机图像准备耗时。 |
| `answer_headers_ms` | 旧版或直连路径的本机观察值，含义依路径而定，单独保留；不能等同于 transport 的真正 HTTP headers 记录。 |
| `answer_first_internal_event_ms` | Agent 收到 Line 第一条内部事件的时间，可能是心跳、生命周期或工具事件。 |
| `transport_prepare_ms` | HTTP 重放计时开始到第一次调用 HTTP 发送之前，含历史整理、序列化等；不包含更早的 JPEG 编码。 |
| `transport_headers_ms` | 从该 HTTP 重放操作开始，到**最后一次尝试**收到响应头。包含准备与此前拒绝尝试的等待，不是单次网络 RTT。 |
| `transport_first_event_ms` | 从重放操作开始，到最后一次尝试解析出第一条非 `alive` 内部事件。可能是 `response.created`、推理或工具事件。 |
| `transport_total_ms` | 从重放操作开始到终态、取消或失败，不包含前面的 JPEG 编码。 |
| `speech_from_begin_ms` / `speech_from_end_ms` | `speech_ready` 记录的语音起点/本段结束到文字进入打断处理入口的时间，含本地判段及转写链路；不是模型执行时延。 |

**上述没有任何一项保证是“网关模型首个文字 token”。** 工具不把 SSE 首包、响应头、内部心跳、工具参数首段或首动作冒充网关首字。HTTP/SSE/WS 的不同起点也不能直接相减得到“纯推理时间”。所有值都是本机观测值，不需要与服务端时钟同步。

## 请求、重试与终态

- `transport_requests` 是带正整数请求 ID 的逻辑 HTTP 操作数。`http_attempts` 对每个操作只取最大 `attempt` 后求和；`http_retry_attempts` 求和 `max(attempt-1,0)`。不能把每条报告上的累计 `attempt` 相加。
- 明确参数拒绝会先产生 `http_rejected` 报告，再产生后续尝试与最终报告；中间拒绝不算一个额外终态。相同数字报告的重复行去重。
- 最后一条为 400/422 拒绝，且没有同请求 `ask_failed` 时，现有日志无法区分“最终拒绝”和“协商中日志被截断”，计入 `transport_rejected_or_unfinished`，不纳入 transport 时延分位数。
- `transport_completed/incomplete/failed/http_rejected/cancelled/not_sent/history_rebuild/transport_error/stream_error/closed_early` 分开计数。无法识别的分类只记 `transport_unclassified`，不回显原值。
- `transport_unknown_results` 表示至少一条报告明确标记 `server_outcome_unknown=true` 的逻辑操作数。取消或连接中断不证明服务未处理，也不证明没有扣费。
- ID 为 0、缺失或非正整数的 transport 只计 `transport_unattributed_records`，不猜测其归属，不参与尝试次数和时延合并。
- `transport_request_bytes` 是最后报告对应请求的**序列化 JSON 请求体**；`transport_attempted_bytes` 是该操作累计尝试的 JSON 请求体字节。它们不含 HTTP 头、TLS、压缩后线上字节或实际到账流量。历史/输入字节与项目数同样取最后报告，分别统计。
- `agent_requests`、`answered_requests` 与 transport 数不一定相等：WS、旁路问题、本地执行和日志截断都可能造成差异，不据此猜测多扣费。

## 首动作、已放弃与暂停

`first_act_*_total_ms` 按 `what` 分成 `step`、`mark`、`no_press` 和 `other`。`step` 是用户最后一个语音采样到实际开始按下/输入的间隔；`mark` 是显示标注的间隔；`no_press` 只表示已经作出决定，最终没有实际按下，不能算作鼠标点击。

**负数原样保留**：动作或标注可以在最后一个语音采样之前发生。`first_act_early_events` 统计所有负的首事件，包括 `no_press`，比较“边说边做”时请查看 `step`/`mark` 各自分布。`asked_ms` 等相对语音结束的分项也允许负数。`first_act_questions/given_up` 是这段语音对应的请求/放弃数，和全运行计数含义不同。

`abandoned_requests` 将相同请求的 `given_up` 与 `called_off` 合并计一次；`called_off_requests` 单列；`abandoned_end_requests` 和 `abandoned_answer_ms` 表示不再等待的回答后来仍有结束事件。已放弃不等于服务已撤销。

`local_app_matches` 只说明明确命令匹配了本地打开应用路径，不能证明应用最终打开成功，也不能仅据此推断整个任务完全没有云请求。`takeover_pauses/resumes` 对应鼠标键盘接管暂停/继续；`task_suspensions/task_resumptions` 对应插入任务时保存/恢复原任务，两组分开，不推断唯一任务数。

## 验证

```powershell
python -B -m unittest discover -s tools/portable -p test_timing.py
```

测试仅创建合成 JSONL，包括跨文件同 ID、分段重启、协商报告与终态、未知结果、负时延、暂停/恢复、输出白名单、异常路径脱敏和只读指定文件。无需真实语音、API 或运行日志。
