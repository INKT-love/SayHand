# 第三方 API 接入

SayHand 的桌面操作模型需要支持**图片输入和工具调用**。可在设置窗口直接连接第三方 API，也可编辑 settings.toml。不要把 Key 写入 settings.toml 或 URL。

## 在设置窗口连接

1. 初次启动时，在“连接账号”中选择“第三方 API”；已经配置过的用户，在设置中选择“第三方 API”模型或打开“账号”。
2. 填写配置名称、协议、API 地址、模型和 Key。支持保存多份配置，再从“已有配置”切换。Responses、Chat Completions、Anthropic Messages、Gemini generateContent 均有明确选项。
3. “高级选项”可以设置推理档位、输出 Token 上限和自定义鉴权头。推理档位选“服务默认”时不发送推理参数；模型需要支持所选档位。Anthropic/Gemini 的专用思考预算尚未映射。
4. “语音转写服务”可选择仅打字、按住快捷键说话，或“免按键，停顿后执行”。模型服务与转写服务可以使用不同的地址和 Key；当前转写配置在第三方配置之间共用。
5. 点击“保存并使用”。Key 通过 Windows DPAPI 加密保存在当前用户的 `.sayhand` 目录；再次编辑时留空会保留已保存的 Key，更改服务地址需要重新输入。通过文件配置时仍可使用环境变量或同目录 `.env`，`key_env` 填变量名。

“测试 API 地址”和“测试转写服务”只读取各自的模型列表，不发起生成或音频转写。提示“接口可达”只说明模型列表接口可用，实际识别和执行需要另行测试。保存不会自动验证生成。

设置底部显示程序、暂停、聆听或连接中断状态，并提供“显示状态岛”恢复入口。连接第三方账号、完成初始引导后会恢复屏幕顶部的状态岛。

## 支持范围

语音意图判断会区分“置信度不足”和“API 请求失败”。HTTP 错误会显示所选模型及状态码，例如 HTTP 503；连接、超时和不完整回复也有独立提示与脱敏日志。API 故障后继续说普通指令不会自动反复请求，可检查模型与接口设置后，在设置中点击“重试 API”或明确说“重试”。手动重试会重新发出上次的语音判断请求。

切换模型时应核对服务实际列出的模型 ID。配置能加载、模型列表接口可达，都不能证明任意模型可以调用；列表未列出的模型应向服务方确认，不能把 HTTP 503 等接口异常解释成“没听懂”。

| endpoint | 请求地址，相对于 url | 鉴权默认值 |
|---|---|---|
| responses | POST responses | Authorization: Bearer |
| chat_completions（也接受 chat/completions） | POST chat/completions | Authorization: Bearer |
| messages（也接受 anthropic） | POST messages | x-api-key，加 anthropic-version |
| generate_content（也接受 gemini） | POST models/模型:generateContent；流式时为 streamGenerateContent?alt=sse | x-goog-api-key |

四种协议均转换截图、工具定义、工具结果和多轮历史；支持 JSON 和 SSE 返回。Chat Completions 支持并行工具调用和分段参数；Anthropic/Gemini 的签名思考内容会随历史保留。用量会转换为 SayHand 的费用统计格式；第三方未返回的用量无法准确估算。

现有的 GET models、POST audio/transcriptions 和可选的 Realtime 语音使用同一套地址拼接规则。Realtime/WebRTC 仍要求服务端实现 SayHand 所用的 OpenAI 语音协议；支持聊天接口不代表支持实时语音。

## OpenAI 兼容服务

将示例地址、模型名和变量名替换为自己的配置：

    [model]
    provider = "gateway"

    [provider.gateway]
    api = "openai"
    endpoint = "chat_completions"
    url = "https://example.com/v1"
    model = "your-vision-model"
    key_env = "GATEWAY_API_KEY"
    max_output_tokens = 8192
    live = ""

api 继续选择原有的提示词和默认值家族（openai/deepseek）；endpoint 选择实际 HTTP 协议，不必根据模型的厂商更改 api。兼容 Responses 的服务将 endpoint 改为 responses 即可。

url 也可填 https://example.com/v1/chat/completions 等完整端点；不重复追加端点，未写 endpoint 时还会自动推断。保留显式的 /v1、/v1beta 和网关前缀，不擅自补版本。根地址必须包含服务实际需要的版本路径。

第三方默认不启用 WebSocket，而是在 HTTP 请求中重发本机保留的历史；[model] session = true 仍然有效。只有明确支持 Responses WebSocket 的服务才设置 websocket = true。官方 OpenAI 的默认连接方式不变。第三方默认不请求 fast 服务层级。

## Anthropic Messages

    [model]
    provider = "claude"

    [provider.claude]
    api = "openai"
    endpoint = "messages"
    url = "https://api.anthropic.com/v1"
    model = "your-claude-model"
    key_env = "ANTHROPIC_API_KEY"
    max_output_tokens = 8192

Messages 要求输出 token 上限，未设置时使用 8192。只有支持图片和工具的模型适用于桌面操作。

## Gemini 原生接口

    [model]
    provider = "gemini"

    [provider.gemini]
    api = "openai"
    endpoint = "generate_content"
    url = "https://generativelanguage.googleapis.com/v1beta"
    model = "your-gemini-model"
    key_env = "GEMINI_API_KEY"

模型名来自 model；即使 url 填了完整的 models/旧模型:generateContent，也按当前 model 生成请求地址。Key 放在请求头，不放入查询参数。

## Azure 和自定义鉴权头

    [model]
    provider = "azure"

    [provider.azure]
    api = "openai"
    endpoint = "chat_completions"
    url = "https://example.openai.azure.com/openai/deployments/your-deployment?api-version=YOUR_API_VERSION"
    model = "your-deployment"
    key_env = "AZURE_OPENAI_API_KEY"
    key_header = "api-key"
    websocket = false

key_header 指定传递原始 API Key 的请求头；默认使用上表中的鉴权方式。查询参数会保留，URL 不能包含 Key、口令、访问令牌或 # 片段。ChatGPT 订阅登录仅适用于官方 OpenAI Responses 地址。

## 第三方语音转写

文字/视觉接口和语音可以使用不同的服务。支持 OpenAI 音频转写的服务可配置：

    [transcribe.openai]
    url = "https://speech.example.com/v1"
    key_env = "SPEECH_API_KEY"
    model = "whisper-1"
    streaming_model = ""
    languages = ["zh"]
    keywords = ["SayHand"]

单个语言作为标准 language 表单字段发送；多个语言和关键词放入 prompt。未设置独立地址时，Responses/Chat Completions 服务可复用当前地址和 Key。Anthropic/Gemini 默认使用独立的 OpenAI 语音配置，不会把它们的 Key 当作 OpenAI Key。

第三方默认不尝试实时转写；现有设置文件中如果明确写了 streaming_model，也请按服务能力修改。可以先点小球打字验证文字/视觉服务，再配置语音。

## 独立实时语音模型

设置首页的“独立实时语音”适用于 DeepSeek、OpenAI 和第三方执行模型。实时语音模型持续接收音频、转写并判断何时交给执行器；当前选择的视觉/工具模型仍负责桌面任务，两边可使用不同服务商、地址和 Key。这里只连接现有的 OpenAI Live 协议，不把普通 Chat Completions、Responses 或 Realtime 转写接口当作 Live。

在该页面单独填写语音服务地址、模型（如 `gpt-live-1.2`）和 Key，再勾选启用并保存。保存启用后，程序会启动持续语音会话，音频发送给该服务并按其规则计费。默认只向语音服务发送音频；勾选屏幕共享后，屏幕也会发送给它。执行模型仍按原有方式接收执行所需的截图。

“检查模型列表”只发起 GET models，不启动麦克风或 Live 会话，也不能证明该中转站支持 WebSocket、Live 会话或实时决策。连接失败不会自动改用其他付费语音提供商。这里复用项目原有的 Live 会话与决策链路，实际延迟、插话判断及连续任务体验仍需要用目标服务逐步验证，不保证复现 Skydive 的全部行为。

文件配置示例见 `examples/third-party-live.toml`。`[provider.<执行模型>] live` 选择语音模型，`[live] url`、`key_env` 独立指定语音服务；`[live] model` 记住所选语音模型，以便从按键模式切回免按键。独立 Key 通过 Windows DPAPI 保存；更改语音地址时需要重新提供 Key，避免把原有凭据发给新地址。编辑执行 API 配置时，选择“已启用独立 Live”会保留这条独立链路。关闭 Live 回到按键模式，原有转写服务配置仍保留。

### Live 边说边做与任务连续性

Live 转写按轮次和版本合并。只要已经明确到可以开始一个步骤，就能在整句话结束前启动：例如“帮我打开 QQ”可先打开，后面的联系人和条件继续更新当前任务。短促的增量合并后再调度，连续补充的语义提交至少间隔 350 ms；这里不包含语音识别、网络或执行模型延迟，也不是端到端性能保证。

普通补充允许已明确的当前步骤完成；“不对、改成、不要”等纠正或转写改写会取消旧计划，并等待执行器报告已完成或部分输入结果。后续只采用新版本的计划，同长度改写也会失效旧计划。旧请求的尾部不能覆盖新任务的上下文。明确的应用打开建议仍可使用原有快速路径，且经过同样的版本和语义检查。

说话期间可先打开明确命名的应用、移动指针或滚动查看；点击、键入、快捷键、拖动和持键会等待话语稳定后重新看图判断，不缓存旧动作以供重放。发送、删除、付款等操作仍遵循确认规则，修改或切换任务不会继承旧确认。明确的临时插单且置信度达到阈值时才保存当前任务；一般补充、纠正和重复判断不会增加暂存。新指令尚未理解时不自动返回旧任务。

有事件 ID 的重放会去重；带来源引用的决策只对应其来源转写，已被否定或改写的前缀不能起步。缺少来源引用的服务按最近转写处理，需要依赖实时模型的语义判断；无法保证任意网关的事件关联正确。事件历史限制 128 条，单轮转写最多 16 KiB；超限暂停并提示重新开始，避免使用截断的指令。断线会阻止旧动作，重连后等待新指令或手动继续。

状态岛和设置显示“实时聆听中 / 等待明确指令 / 边听边做 / 正在修正任务”。新增的调度日志记录版本、轮次、字符数、提交和动作派发耗时等指标；`live_first_action.ms` 从收到本轮第一段转写算到首个动作派发，不等同于麦克风开口延迟。音频模式也会向已配置的 Live 服务传递当前任务和执行结果摘要，用于区分补充与插单。验收进度见 `incremental-live-checklist.zh-CN.md`。

## 第三方免按键语音

第三方账号的“免按键”使用本机检测语音和停顿，再调用上面的转写接口；识别文字交给当前桌面模型。它不要求服务商支持 OpenAI Realtime，也不会因为切换说话方式而请求云端 Live 模型。转写服务可以运行在本机，例如提供兼容接口的 SenseVoice 服务。

文件配置时，在当前 provider 中设置：

    live = "transcribe"
    transcribe = "openai"

再为 `[transcribe.openai]` 填写地址、模型和 Key 变量名；本机服务的 `streaming_model` 应设为 `""`。这些设置并不安装或启动本机转写服务，需要先准备对应服务。

开启后会持续使用麦克风，本机检测到人声后先暂停当前操作，无需等待转写或模型响应。短暂停顿会合并，重复识别和语气词会过滤。完成转写后，使用当前模型做一次仅文字的意图判断：补充、修正和继续说明沿用当前任务；只有高置信度的独立请求才暂存原任务，完成后自动返回。背景解说、非指令和不完整的话不会直接创建任务；判断不明确或失败时保持暂停。意图判断使用所选 API，产生该服务的文字请求用量。只有转写地址在本机时，原始音频才留在本机；执行模型仍会收到文字和截图。

| 想做什么 | 说法或入口 |
|---|---|
| 插入临时任务 | 执行中说明确的独立请求，例如“先帮我打开 QQ，等会继续整理文件” |
| 提前回到原任务 | “继续刚才的任务”“继续之前的任务”；也可在设置中点击“暂存任务” |
| 继续当前被打断的任务 | “继续”“接着做” |
| 修正当前请求 | “不对，改成……”；不会另存为临时任务 |
| 放弃最近的暂存任务 | “取消之前的任务” |
| 停止当前任务并取消自动返回 | 说“停止”或双按 Esc；暂存任务仍可手动恢复 |
| 停止操作并暂停持续聆听 | 点击状态岛“停止” |
| 查看或清空误存任务 | 设置中展开“暂存任务”查看列表；点击“停止并清空任务”并确认，或说“清空所有任务” |

支持逐层插入和返回，最多暂存 8 个任务，进度保留在当前进程内；退出或重启程序不会保留这份暂存列表。恢复会使用新截图重新判断下一步，不重放原来的动作队列；已完成、部分输入和执行结果不明的步骤都会写入进度。原有待确认操作不会自动获批，恢复后需要重新确认。

空识别会返回原任务；转写或意图判断失败时保持暂停，可重说或点击继续，不自动重试结果不明的意图请求。清空会停止当前和暂存任务并暂停聆听，日志保留，不执行列表中的任务。已经生效的点击、发送等操作无法通过打断撤销。人声检测和语义判断受麦克风、噪声、转写质量与模型能力影响，此模式没有说话人身份识别或云端 Live 的全部语音能力。

## 参数与验证

第三方聊天请求不携带 Responses 专属的 store、service_tier、previous_response_id 或 configuration_update。非默认的 reasoning effort 目前只映射到 Chat Completions 的 reasoning_effort；Anthropic/Gemini 的专用思考预算不在此配置范围。

Chat Completions 的输出上限按模型名适配：GPT-5 及更新版本、o1/o3/o4 使用 max_completion_tokens，其他模型名使用 max_tokens。

仓库内的测试使用本机模拟 HTTP 服务，覆盖实际请求路径和鉴权、JSON/SSE、流式工具参数、多轮结果回传、签名和用量转换。没有使用真实 Key 或付费推理验证特定服务商。模型是否会正确操作电脑仍取决于其视觉和工具调用能力。
