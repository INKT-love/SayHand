# v0.2 → v0.3 离线设置迁移

需要 Python 3.11 或更新版本，仅使用标准库。工具与 Rust 程序独立，不启动 SayHand、麦克风、本地转写服务或网络请求。

先预览：

```powershell
python -B tools/portable/migrate.py "D:/OldSayHand/settings.toml"
```

默认只输出 JSON：可迁移的安全字段名、固定警示代码、`created: false`。服务和 provider 的名字统一显示为 `<id>`；地址、模型、`key_env` 的具体名称、原文件内容及路径都不输出。

明确创建一个**尚不存在**的新设置文件：

```powershell
python -B tools/portable/migrate.py "D:/OldSayHand/settings.toml" --output "D:/NewSayHand/settings.toml"
```

目标父文件夹必须已存在。工具使用独占创建，已有目标一律拒绝，不提供覆盖开关；原设置只读。成功退出码为 `0`，拒绝或读写失败为 `2`。错误仅输出固定错误代码，不回显 TOML 解析错误、地址或敏感值。输出明确指定后，生成文件会包含正常配置值及凭据**引用**。

## 映射

| 旧设置 | 新设置 |
| --- | --- |
| `provider.codex` 等第三方执行模型 | `service.<id>`，由 `provider.custom.service` 选择 |
| `endpoint = "responses"`、`gpt-6.1-sol`、`effort/think = "low"` | 明确保留为 `format = "responses"`、原模型、原推理档位 |
| `key_env` | 原字符串原样保留，不重新计算存储名称 |
| `live = ""` | `hear.always = false`，按键说话 |
| `live = "transcribe"`／`"deepseek"` | `hear.always = true`，常开转写 |
| 独立 Live 模型 | 保留 `live` 地址、模型和引用，`hear.by = "openai"` |
| DeepSeek 原生云转写 | `hear.by = "deepseek"`，使用 `/v1/tools/asr` 对应配置 |
| 旧 OpenAI 槽内误放的 DeepSeek 原生地址 | 改到原生 DeepSeek 路径，仍保留原 `key_env` 引用 |
| 本机／局域网转写 | 保存成 `backup = true` 的 service，不选择、不启动 |

ASR 模式下，有明确配置的 DeepSeek 云端引用时优先选择它，不读取 Key 来判断账号是否可用。仅有本地转写时，新配置暂设 `hear.by = "none"`：保留备用项，后续由用户显式选择。原先已关闭语音则继续关闭；已有独立 Live 模式不会被换成普通 ASR。

复制通用安全设置采用字段白名单。旧 `websocket`、`model.custom_provider` 和 provider 内的旧语音选择字段不写回；目标使用 v0.3 的 `service`／`hear` 结构。未知字段不会复制。`form` 是普通自定义转写的显式协议，不自动探测其他协议，不自动启动本地备用。

## 凭据边界

- 只打开命令行指定的 `.toml` 文件；不读取 `.env`、Windows 注册表、凭据文件或凭据环境变量的值。
- `key_env` 只保留名称。同一 Windows 用户继续使用原 `%USERPROFILE%/.sayhand/<key_env>.dat` 时，v0.3 的现有读取逻辑仍能读取旧名称。工具不打开、解密或复制这些文件，也不新增来源绑定。
- 两个版本因此会共享这些凭据引用。在新版 UI 中删除／断开迁移进来的账号，可能影响旧版使用同名凭据；迁移工具不会执行删除或断开。
- 换电脑、换 Windows 用户，或者 Key 仅存在旧安装旁的 `.env` 时，需用户另行重新配置凭据；迁移成功不代表凭据存在或服务可用。
- 拒绝内联 Key、token、password、Authorization 等字段，以及可识别的 Key／Bearer／私钥内容。所有地址拒绝用户信息、片段和查询字符串，包含非敏感查询参数的地址也要求先人工审阅，避免将未知网关凭据带入新配置。
- 远端地址必须使用 HTTPS／WSS；HTTP／WS 仅允许本机和私有网络。引用同一个 Key 名称却指向不同来源的 service 会拒绝迁移，避免悄悄改变凭据用途。
- 不检查网络、模型列表、推理、转写准确率、收费或账户状态；不迁移运行中的任务、历史、提示词、日志和录音。

## 合成自测

```powershell
python -B -m unittest discover -s tools/portable -p test_migrate.py -v
```

所有输入均由测试在临时文件夹创建，不使用已安装程序的设置或个人凭据。Rust 配置兼容性仍应由整合分支的统一编译／配置测试最终确认。
