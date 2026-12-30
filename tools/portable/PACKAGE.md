# 干净的 0.3 便携发行包

`package.py` 使用 Python 3.11 标准库和本机 Git，把指定提交的官方资源与明确传入的两个二进制打成新目录和 ZIP。它不启动 SayHand，不探测 API，不读取安装目录、`.env` 或凭据存储，也不携带本机语音模型。所需 Git 对象须已存在本机；禁止部分克隆的隐式补取，缺失时直接失败。

先安装项目现有的 Rust 和 UI 测试依赖（在 `tools/ui` 中准备 `jsdom`），确认仓库干净。每次开发后运行 `python tools/baseline.py`。它使用离线 Cargo 依赖、模拟桌面和本地回环服务，分别对 A、B 跑作者的八类行为测试和新增保护，再验证设置页。清单见 [baseline.txt](../baseline.txt)，跳过、缺项和失败都不通过。测试结果绑定本次 Git 提交、两份测试程序、脚本及清单，存放在 `target/baseline/`。打包入口会拒绝缺少记录、两版不全、代码未提交或记录过期的发布。要验证仅含悬浮球改动的工作树，请使用 `python tools/baseline.py --placement-pr <工作树路径>`。

在准备发布的同一提交构建两个入口，并为这些依赖生成第三方许可。A 构建不启用 `smart-interruptions`；B 构建启用该 feature。二进制须分别保存在独立目录，避免把 A/B 覆盖混用。`--commit` 必须是实际构建所用的完整 40 位提交号；资源只取该提交的 Git 内容，忽略尚未提交的改动。

在仓库根目录运行，例如：

```powershell
$releaseCommit = git rev-parse HEAD
python tools/portable/package.py --bin-dir D:/Build/SayHand-A --licenses D:/Build/THIRD-PARTY-LICENSES.txt --output-dir D:/Packages/Clean --variant A --commit $releaseCommit
python tools/portable/package.py --bin-dir D:/Build/SayHand-B --licenses D:/Build/THIRD-PARTY-LICENSES.txt --output-dir D:/Packages/Clean --variant B --commit $releaseCommit
```

`--bin-dir` 内必须有非空的 `sayhand.exe` 和 `terminal.exe`。后者在包中命名为 `sayhand.com`。`--licenses` 是用项目的 `python tools/third_party.py THIRD-PARTY-LICENSES.txt` 为本次依赖生成的 UTF-8 文本；生成许可这一步会使用 Cargo，打包脚本本身不使用 Cargo。

输出名称为 `SayHand-v0.3.0-A-Continuous-<12位提交号>` 或 `SayHand-v0.3.0-B-Smart-<12位提交号>`，同时生成同名 `.zip`。已存在的目录或 ZIP 一律拒绝覆盖。写入中断时保留不完整产物供检查，处理原因后改用全新输出位置。

固定白名单如下，脚本不会递归复制来源目录：

| 来源 | 包内文件 |
| --- | --- |
| `--bin-dir/sayhand.exe` | `sayhand.exe` |
| `--bin-dir/terminal.exe` | `sayhand.com` |
| `--licenses` 指定文件 | `THIRD-PARTY-LICENSES.txt` |
| README 引用的 12 张说明图 | 只允许 docs/images 内列出的固定文件名 |
| 指定提交的 `LICENSE`、`README.md`、`README.en.md`、`AB-TESTING.md`、`.env.example` | 同名文件；示例环境变量必须全部为空值 |
| 指定提交的 `defaults/settings.toml`、`defaults/one-by-one.toml`、两种设置说明 | `defaults/` 内的同名文件 |
| 指定提交的 `defaults/prompts/openai/`、`deepseek/` 各四个提示文件，以及 `live/` 的三个提示文件 | `defaults/prompts/` 内这 11 个固定文件 |
| 上述干净默认设置、两种设置说明、11 个提示文件 | 再复制到根目录 `settings.toml`、两种设置说明及 `prompts/`，作为首次启动的可编辑配置 |
| 打包器生成 | `build-info.json`、`SHA256SUMS` |

归档中的 README 把相对 Rust 源码链接改为个人 Fork 同一提交的链接，图片保留本地路径。界面、图标等资源由官方构建嵌入二进制，无需再复制整个 `assets`。包中不包含用户启动器、本地模型/虚拟环境、迁移产物、用户服务设置、聊天记录、截图、日志、备份、`.env` 或凭据文件。它适合全新解压后配置账号；现有用户的配置迁移和显式本地备用部署另按相应流程处理，不往此干净包叠加私人文件。

`build-info.json` 记录声明的提交、A/B feature、资源与输入文件哈希，不记录输入绝对路径。`SHA256SUMS` 覆盖除自身外的全部包内文件。命令还打印 ZIP 的 SHA-256；这些哈希用于核对完整性，不证明发布者身份。

相同 Git 提交、二进制字节、许可字节和 variant 会生成逐字节一致的 ZIP：文件按名称排序，时间固定为提交时间（按 ZIP 范围/两秒精度裁整），权限固定，使用 `ZIP_STORED` 避免压缩库版本差异。ZIP 体积因此接近原文件总大小。输出位置和打包时间不影响归档内容。

打包器不验证外部二进制是否真的来自声明的提交或 feature，也不审核许可文本的依赖完整性。发布前应核对这两项，并在构建时使用用户目录之外的 `CARGO_HOME` 或编译器路径映射，避免 Rust 二进制嵌入个人源码路径。打包成功只证明固定清单已收集和写出，不代表 GUI、麦克风、真实 API 或语音服务通过了运行测试。

离线复验打包行为：

```powershell
python -m unittest discover -s tools/portable -p test_package.py -v
```

测试只使用自动清理的临时合成文件和模拟的 Git 只读返回值；不会构建、执行真实 EXE、写 Git 对象、发网络请求或接触现有安装包。覆盖白名单、忽略未提交/运行数据、A/B 元数据、全部哈希、ZIP 可复现性、重复输出拒绝、缺失输入及非空示例凭据拒绝等情况。
