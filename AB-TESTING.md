# SayHand 0.3：连续执行与智能打断

本分支基于 Lenfaa/SayHand 的 v0.3.0。两版由同一份源码编译，执行服务、听写、点击保护和状态岛相同，只有 B 打开了 Cargo 功能 smart-interruptions。

| 场景 | A · 连续执行 | B · 智能打断 |
| --- | --- | --- |
| 刚听到人声，或普通补充、背景声 | 保留当前动作和请求 | 相同 |
| 说一半已足以行动 | 允许提前开始 | 相同。只对可能切换任务的前缀等候补全 |
| “插个任务，查看明天的日期” | 按原版追加或改口处理 | 当前任务还没结束时，记录进度后转去处理这件事 |
| 临时任务完成 | 无任务栈 | 听写、确认和用户接管都已结束，且没有新话时，自动继续最近暂存的任务 |
| 明确停止 | 停止当前工作 | 同样停止，不自动恢复；已暂存的任务可手动继续或清空 |

**先退出托盘中的旧实例，再启动另一版。** 设置首页有 A/B 标记。切换前结束当前任务，暂存栈只存在于本次进程中。便携目录分开保存配置；同一 Windows 用户的凭据引用、偏好和使用记录可能共用。

### 本次修复的验收重点

- 操作模型 → 自定义 API → 编辑服务 → 接口与高级设置 → 点击坐标。图片像素和 0–1000 千分制适用于整屏及放大复核；如果一直偏向一边，先核对坐标制。
- 慢复核会按服务响应速度等待，未确认时不点。测试时可在等待中按停止。
- 连续说“嗯，接着按日期排序”“不对，改按名称排序”。两版都保留补充和纠正；B 仍支持明确插单。
- 在 AI 输入期间按住球体：应先停住输入。拖动后在同一窗口继续，普通点击则接管；若焦点或画面已变化，应重新核对。
- 用设置里的“悬浮球与托盘”调整样式。字幕不得盖住停止或确认按钮。隐藏入口后再启动主程序可找回。

## 怎么比较

1. 两版用同一执行模型、听写方式、屏幕缩放和语速。在临时文档里说“写下本周计划”，再补充“第一条写整理书桌”。看普通补充会不会把当前工作停掉。
2. 在较长的输入中说“插个任务，查看今天星期几”。B 会等执行器报告实际输入进度，再接新任务。新任务完成后，观察旧任务是否继续、文字是否重复。若需要，说“继续刚才的任务”或从设置继续。
3. 再试“先别，改成明天”、停顿、重复同一句、点停止、手动移动鼠标、确认框出现时插话。确认请求不会被插单当成同意；停止后不应自行恢复。B 里“清空暂停任务”只清暂存，“清空所有任务”也停止当前任务。
4. 比较小图标、菜单栏和相邻复选框时，使用相同尺寸的测试窗口。记录点对、误点、未点击和耗时。目标消失、复核结果不一致、焦点改变或拖动落点已变时，预期是重新看或停止。

临时任务由明确表达触发，**不是任意打断都能自动理解**。最明确的说法是“插个任务，……”；“先帮我……”更保守，普通纠正仍留在原任务。保存上限 8 个。已实际完成的鼠标或键盘操作不会被撤销。

## 服务与速度

- 在执行服务里新建或编辑第三方 API。可明确选择 Responses、Chat Completions、Messages 或原生 Gemini GenerateContent。高级设置里可配置推理档位、请求头名称和输出上限。手动选择协议无需先做付费探测；自动模式需已有可用的检测结果。检测需要额外请求，实际项目和费用以服务商为准。
- 语音服务单独选择。DeepSeek 或其他分段转写服务能在停顿后分片回传；真正的流式转写还取决于服务是否支持对应协议。支持实时文字不表示具备 Live 的意图判断能力。识别失败不自动重传录音。检查地址与协议后重新聆听。
- 第三方普通速度下，慢首字不会自动触发第二个推理请求。断流导致结果不明时，先核实服务端记录，再决定是否点重试。快速模式和额外复核可能增加请求。第三方“联网生成使用摘要”默认关闭，保留本地简记；明确要求记住的偏好仍可单独处理。
- 只有第三方模式下完整、单一的打开或切换命令，且开始菜单中存在唯一完整匹配时，才有机会省去执行推理。不会按某个应用的名字或谐音改写指令；有歧义、否定、多步或个人偏好时走正常判断。云端听写本身仍可能计费。
- DeepSeek 先用普通复核；需要每次按下前复核时，可打开“精确点击”。放大复核无法保证每次命中。诊断时对比转写结束、请求准备完成、第一段响应、首个动作与总请求次数。网关首字用时只覆盖其中一段；本机费用是估算，不代替网关账单。

## English

Exit the previous tray instance before opening the other build. Use identical model, speech and display settings. A keeps the upstream continuous flow. B accepts explicit detours such as “before that, check tomorrow’s date”. It waits for any partial keyboard action to report its progress, then resumes the last saved task after the detour finishes. Say “resume previous task” to return manually. Stopping disables automatic resumption. Saved tasks do not survive exit.

Select an execution service and a separate speech service. Manual protocols do not require a paid probe. Normal custom mode avoids a second request solely because the first token is slow. If the provider may already have processed a request, check it before retrying. Remote background summaries are opt-in. Speech recognition is not the same as a Live intent decision. The clean ZIP does not include a private profile, launcher or offline recognition model.
