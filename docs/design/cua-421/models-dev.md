# 从 models.dev 核对模型输入能力

2026-12-26，使用 [models.dev 完整目录](https://models.dev/catalog.json) 与 AIPP 仓库中的[引导目录](../../../src-tauri/src/onboarding/recommendation-catalog.json)离线交叉检查。统计单位为提供商下的模型条目。未读取用户模型库，未发起推理，未修改任何账号的能力开关。

## 哪些能自动匹配

models.dev 的 [API 说明](https://github.com/anomalyco/models.dev/blob/dev/README.md)区分基础模型与各提供商提供的具体接口。读取 `providers[提供商].models[模型 ID].modalities.input`。图像、音频、视频分别看 `image`、`audio`、`video`。输出类型、附件支持、工具调用都不能替代输入类型。音频输入也不保证提供转写端点。

- 330 家提供商，10,844 条记录。7,540 条声明图片输入，914 条声明音频输入。
- AIPP 内置引导目录共 10,046 条，按提供商 ID 和完整模型 ID 可直接匹配 8,923 条，其中 6,062 条声明图片输入，758 条声明音频输入。匹配数量不代表当前选用的账号实际可调用。
- 164 个相同拼写的模型 ID 在不同提供商的图片输入标记上存在差异。以下为按原始 ID 精确匹配的结果，未把前缀或后缀相似的型号合并。

| 精确 ID | 列出该 ID 的提供商 | 其中标记图片输入 | DeepSeek 官方目录 |
| --- | ---: | ---: | --- |
| deepseek-flash | 5 | 4 | 支持 |
| deepseek-v4-flash | 27 | 3 | 支持 |
| deepseek-v4.1-flash | 53 | 48 | 未列出这个拼写 |
| deepseek-v4-pro | 43 | 0 | 仅文字 |

[DeepSeek 官方视觉文档](https://api-docs.deepseek.com/guides/vision/)也说明 deepseek-flash 可处理图片。各网关记录存在差异，目录缺项不能推断为不支持。对自建转发地址，不能仅凭 OpenAI 兼容协议认定为 OpenAI 官方账号。

## 复核方法

将公开目录保存为 `tmp/cua-models-dev.json`，在仓库根目录运行 `node docs/design/cua-421/compare-model-inputs.mjs tmp/cua-models-dev.json deepseek deepseek-flash`。可将末尾两项替换为其他提供商 ID 和完整模型 ID。默认只输出建议，找不到精确条目时输出 `candidate: null`。上游会更新，后续下载的数字可能不同。

维护内置快照时，将命令最后两个参数换为 `--bundle YYYY-MM-DD`，填写公开目录的获取日期。脚本只更新快照中已列出的提供商。

## 已接入的逻辑与上线范围

- AIPP-helper 每日生成推荐目录时，在每个提供商的具体报价条目里保留 `inputs`。它来自 `modalities.input`。原有的 `input`、`output` 仍是价格。无需上传本机的提供商设置、模型清单、录音或截图。
- 客户端打开模型列表或实时协助时，在后台复用首次引导预设和缓存。缓存未满 24 小时直接使用。本地内置 [8 家提供商的输入能力快照](../../../src-tauri/src/onboarding/model-inputs.json)，供首次启动、无网络或旧版服务还没有输入列表时使用。AIPP-helper 发布新代码并更新缓存后，才能获取扩展目录。
- [匹配规则](../../../src-tauri/src/db/model_inputs.rs)要求服务地址与完整模型 ID 匹配，优先使用型号专属地址。不同提供商在同一地址和同一型号有冲突时，只补齐各方一致的输入能力。模型别名、显示名以及相似前缀不参与匹配。目录只补齐图片、音频、视频输入，保留接口已声明的能力。
- 模型预览、模型列表、实时协助的语音和视觉选择、请求取数共用同一规则。自动结果在读取时合并。重新选择模型时仅写回发现接口的原值。手动开关以本机提供商记录、完整模型 ID 和输入类型为单位优先，重新拉取型号后依然生效。删除提供商会清理对应选择。
- 旧版只保存布尔值，无法从 `false` 判断用户是否曾手动关闭。升级后如果旧型号被目录补齐，可以在「管理模型输入能力」重新关闭。手动优先标记保留在本机，原始输入标记沿用现有同步流程。

目录匹配不能替代实际接口验证。核对模型时请用非敏感测试图片，并留意云端推理费用。
