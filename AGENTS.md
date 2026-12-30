# SayHand 0.3 development baseline

- Keep all eight behaviors in the upstream README: streaming multi-action execution, pre-click screen validation, short pointer loans with movement compensation, early speech and cancellation, active/idle speech routing, 20-second replay, scroll-following annotations, and enlarged target verification.
- For every change on the personal integration branch, commit locally, run `python tools/baseline.py` in a clean checkout and require both A and B, plus the offline settings tests, before pushing or packaging. The exact list is in `tools/baseline.txt`. Keep tests for the old behavior when adding a mode. A skipped/ignored, missing or failing required case is a failure. Do not silently weaken deadlines or change the expected actions to work around a failure.
- A placement-only contribution is checked from the personal checkout with `python tools/baseline.py --placement-pr <path-to-placement-checkout>`. Keep personal service and task switching changes out of that PR.
- Use separate build output directories for unrelated checkouts. Run tests on synthetic fixtures and localhost services. Do not start the real desktop, microphone or paid endpoints for routine regression tests.
- See [the offline build instructions](tools/portable/PACKAGE.md). Keep runtime settings, credentials and machine-local speech resources out of Git and clean ZIPs.

## 设置页保持简洁

- 尊重原作者的设计取向：设置页只保留常用、必要的选项。新增的可调参数（如等待时间、阈值和偏移量）默认只放在 `settings.toml`，不要在设置页新增开关、输入框或高级设置分组。
- 让默认值开箱即用，在配置文件注释和中英文设置说明中写清用途、默认值、单位和取值范围。只有用户或原作者明确要求在界面中提供时，才增加相应控件。
- 提交 PR 前检查设置页的变更，确认没有把仅需配置文件支持的参数带进 UI。
