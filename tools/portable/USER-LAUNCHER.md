# 便携包用户启动器

`UserLauncher.cs` 编译成三个相同逻辑的入口，可在两个成品包复用。启动器不会写入、复制、替换或删除任何 `settings.toml`；不会读取 Key 内容、`.env` 或 Windows 凭据存储。

| 入口 | 行为 |
| --- | --- |
| `SayHand-Voice.exe` | 保留旧别名；无参数启动同目录 `sayhand.exe`，不读取 `speech` 或设置，不启动本地模型 |
| `SayHand-Cloud.exe` | 与 Voice 相同；具体云服务由原主设置决定 |
| `SayHand-Local.exe` | 用户显式选择本地备用；验证绑定后启动本包运行时，再启动 `sayhand.exe --local-speech-service <id>` |

通用入口也接受 `--local`、`--cloud`；本地模式可用 `--service <id>` 消除多个匹配备用项的歧义。已有 SayHand 进程时，本地入口要求先从托盘退出，不终止或接管已有进程。Voice／Cloud 保持原生无参数启动和已有窗口唤起行为，不能对运行中的实例强制切换模式。

## Rust 接口

主程序需要把以下命令识别为 **GUI 启动**：

```text
sayhand.exe --local-speech-service speech_openai
```

该参数只在内存中将 `hear.by` 设为 `custom`，将 `transcribe.custom.service` 设为给定 ID；保留用户原来的 `hear.always`，所以原先按键说话仍按键，原先常开仍常开。重读配置后仍应保留本次显式覆盖，设置页面／账号保存不能把该覆盖写回用户主配置。普通无参数启动不带该覆盖。

启动器仅接受已迁移／明确配置的备用项，以下字段必须与包内服务配置严格匹配：

```toml
[service.speech_openai]
name = "Local speech backup"
url = "http://127.0.0.1:18770/v1"
key_env = "SAYHAND_LOCAL_ASR_KEY"
speech_model = "sensevoice-int8-zh-en"
speech_protocol = "form"
backup = true
```

端点可为根地址、`/v1`、`/audio/transcriptions` 或 `/v1/audio/transcriptions`。主机必须是 `127.0.0.1`，协议必须是 `http`，不接受用户信息、查询参数或片段。启动器不凭名字、相似地址或 `auto` 猜测服务，也不修改上述字段。

## 包内运行时接口

父级交付流程负责复制运行时和修改下面的 JSON；本源码／编译脚本不会部署它。每个包必须有独立端口、实例 GUID，以及指向**该包** `sayhand.exe` 的绝对 `owner_executable`。

固定文件布局：

```text
sayhand.exe
settings.toml
speech/
  config.json
  neural/
    server.py
    venv/Scripts/pythonw.exe
    model/model.int8.onnx
    model/tokens.txt
```

`speech/config.json` 至少包含以下非秘密字段；原运行时需要的其它非秘密字段可以保留：

```json
{
  "port": 18770,
  "model": "sensevoice-int8-zh-en",
  "instance_id": "63db444f-54e3-49fd-bec4-651f06b396fe",
  "key_env": "SAYHAND_LOCAL_ASR_KEY",
  "owner_executable": "D:\\PortableSayHand\\sayhand.exe"
}
```

Python 启动参数为 `server.py --config speech/config.json` 的绝对路径版本，工作目录为包内 `speech`。不通过 shell，不弹控制台，不更改凭据变量。`key_env` 仅作绑定核对，启动器不解析其值。

服务须监听 `127.0.0.1:<port>`，并提供 `GET /health`，返回：

```json
{
  "service": "sayhand-local-speech",
  "model": "sensevoice-int8-zh-en",
  "instance_id": "63db444f-54e3-49fd-bec4-651f06b396fe"
}
```

健康检查禁用代理与重定向，单次总计约 500 毫秒，回复上限 8192 字符；总等待约 40 秒。端口已占用时拒绝启动，即使旧服务健康签名相似，也不会重用或停止它。

## 进程所有权

本地入口持续驻留，直至它启动的 SayHand 进程退出。新建 Python 服务及后代单独分配到 Windows JobObject，带 `KILL_ON_JOB_CLOSE`；SayHand 退出、启动失败或启动器结束时，仅清理本次拥有的服务。不会枚举／结束 Python 进程，不按端口杀进程，不影响其它目录版本的服务，不自动重启或换云服务。

运行时仍应保留原 `owner_executable` 退出检测，作为异常启动窗口内的补充保护。模型／Python 的实际加载仍需交付阶段单独实测；离线自测不会启动模型。

## 离线编译与自测

需要机器自带的 .NET Framework C# 编译器，无需 NuGet 或网络：

```powershell
.\tools\portable\build-user-launcher.ps1 -OutputDirectory "D:/Build/LauncherCheck" -SelfTest
```

拒绝覆盖已有启动器输出；重复构建请另选空目录。三个用户入口为 Windows GUI 子系统，另生成控制台 `SayHand-Launcher-SelfTest.exe` 供验证。

自测使用合成 TOML／JSON 验证分支、绑定、健康签名、重复字段及多行内容，并启动两个隔离的**自检程序自身**子进程，实际验证关闭 Job 只结束被分配的那个子进程。两个测试子进程都由测试清理；不启动 SayHand、本地 ASR、模型、麦克风、GUI、网络或用户配置。

`--verify` 只做文件／绑定检查，绝不健康探测或启动任何程序；云模式甚至不会读取设置或 `speech`。错误只输出固定代码或固定中文说明，不回显路径、配置内容或服务回复。

## 复用现有本地识别器

本机备选只在个人测试目录里使用。复用旧版 SenseVoice 运行环境和模型时，先在新的
目录中准备模型、venv 和独立的监听端口，再从源脚本生成新的服务文件：

~~~powershell
python -B tools/portable/local_speech.py D:/Old/speech/neural/server.py D:/New/speech/neural/server.py
~~~

该命令通过语法树替换旧的 normalize 函数，不执行源脚本，不覆盖已有文件。
只清理识别器标签、前后空白和 Unicode 的等价表示，不按软件名替换同音词。
语音识别结果与执行动作分离：只有明确的单应用指令和唯一的完整安装名称才能本地匹配。
本地模型和上述运行环境不随干净的 ZIP 分发。
