# 模型与提供商

多模型支持模块允许用户连接和管理多种大语言模型提供商。普通对话通过 rust-genai 接入，实时通话使用独立的 WebSocket 连接。

普通 API 提供商按模型代码与提供商实例绑定。接入本机智能体时，先确认可执行程序、配置目录和账号，再看[Agent 与 ACP 通道](./Agent与ACP.md)的启动、权限请求和会话恢复。辅助任务另查[各功能如何选模型](../19-AI与自动化配置.md#各功能如何选模型)。

[提供商管理](#llm-提供商管理) · [模型配置](#模型配置) · [模型切换](#模型切换) · [Copilot](#github-copilot-集成) · [分享](#provider-分享)

## LLM 提供商管理

### 提供商配置
- 支持添加多种 LLM 提供商（OpenAI、Anthropic、Google 等主流提供商）
- 每个提供商可配置 API Key、Base URL、API 版本等参数
- API Key 可以引用凭据保险箱中的凭据，模型请求只发往保存时确认的接口地址。分享这类 Key 需要单独确认。Claude Code 助手不能使用这类引用。见 [凭据保险箱](../22-凭据保险箱.md#在配置中引用)。
- 提供商配置持久化到 SQLite 数据库
- 支持多提供商同时启用。关闭某个提供商后，已绑定它的助手会在下次请求时提示该提供商已停用。重新启用后，可以在原会话继续使用原模型。
- 设置页的提供商表单与 MCP 设置使用一致的细浅色边框。
- 有默认端点的提供商可将接口地址留空。Google Vertex AI 根据认证方式自动生成接口地址。
- 非空接口地址 必须是带主机名的 HTTP(S) 基址，不能包含空白、反斜杠、账号密码、查询参数或片段。无效值在字段旁提示，模型列表及对话请求在联网前拒绝，不会回退到默认外部地址。

### 新增提供商向导

点击提供商列表的「+」打开三步向导（`NewProviderWizard`）：

1. **选择 API 类型**：所有类型以网格平铺，分「模型 API」与「本地智能体」两组，点击即进入下一步。移动端不显示本地智能体。
2. **连接信息**：名称预填为类型名（重名时追加序号）；有默认端点的类型预填默认接口地址，可修改；填写 API Key（支持引用保险箱）。新建和编辑提供商时，若全局代理地址为空，「高级配置」中的代理开关会禁用，可点击旁边的链接前往「网络与代理」。保存代理地址后，回到提供商即可开启代理。点「下一步」时创建一个未启用的草稿提供商并写入这些配置。
3. **选择模型**：用刚写入的配置自动获取模型列表，可搜索、勾选，也可输入模型 ID 添加自定义模型；获取失败时显示原因，可重试、返回修改或只添加自定义模型。至少勾选一个模型或添加一个自定义模型后，才能点「完成」写入模型并**启用**提供商，列表自动选中它。

GitHub Copilot 在第二步只填名称，点「完成」即创建并启用，授权在详情页完成。向导未完成就关闭（关闭按钮、Esc、离开设置页）会删除草稿；回到第一步换类型也会删除旧草稿。点击弹窗外部不会关闭向导。

**类型标识**：打开向导时并行检测本机已安装的本地智能体（复用详情页的 `check_acp_library` / `detect_native_agent_environment`，结论与会话实际启动的程序一致），卡片上标「本机已安装」；已经用来创建过提供商的类型标「已添加」（多个时显示数量）。

**本地智能体的默认配置**：第二步显示本机环境（程序版本与路径，原生智能体另显示 Node.js），并通过 `read_local_agent_defaults` 只读地读取智能体自己的配置文件：

| 智能体 | 配置文件 | 读取内容 | 处理方式 |
|---|---|---|---|
| Codex | `~/.codex/config.toml`（含 `profile` 选中的 `[profiles.*]`） | `approval_policy`、`sandbox_mode`、`model`、`model_reasoning_effort` | 审批策略与沙箱模式预填并写入提供商（AIPP 启动 Codex 时显式指定这两项，不写会用 AIPP 默认值覆盖）；不支持的取值（如 `on-failure`）提示后用 AIPP 默认值 |
| Claude Code | `$CLAUDE_CONFIG_DIR` 或 `~/.claude` 下的 `settings.json` | `permissions.defaultMode`、`effortLevel`、`model` | 仅展示：AIPP 未设置时 Claude Code 自己读取这些值，写进提供商会把值固定住 |
| Kiro | `~/.kiro/settings/cli.json` | `chat.defaultAgent`、`chat.defaultModel` | 仅展示 |
| Pi | `~/.pi/agent/settings.json` | `defaultProvider`、`defaultModel`、`defaultThinkingLevel` | 仅展示 |
| OpenCode | `~/.config/opencode/opencode.json(c)` | `model`、`small_model` | 仅展示 |
| ACP | — | 依次检测各 ACP CLI | 默认选中第一个已安装的 CLI 并写入 |

可以在向导中先选已有的本机配置目录，切换后重新读取默认配置。Cursor、Antigravity 不预填配置文件内容。目录内没有配置文件或文件解析失败时会提示，不影响创建。指定的目录本身必须存在。各通道的目录与作用范围见[本机配置目录](./Agent与ACP.md#本机配置目录)。

### 提供商 CRUD
- `add_llm_provider` - 添加新的 LLM 提供商（未启用），返回新提供商 ID
- `get_llm_providers` - 获取所有已配置的提供商列表
- `get_filtered_providers` - 获取过滤后的提供商列表
- `update_llm_provider` - 更新提供商配置
- `delete_llm_provider` - 删除提供商
- `export_llm_provider` - 导出 LLM 提供商
- `import_llm_provider` - 导入 LLM 提供商

### 读取和保存提供商配置
- `get_llm_provider_config` - 获取 LLM 提供商配置
- `update_llm_provider_config` - 更新 LLM 提供商配置

---

## 删除与刷新

- 删除提供商会清理所属模型、提供商配置及请求模式偏好；助手模型槽位保留为未绑定状态，不会自动选择其他模型。历史消息保留，并解除模型 ID 引用。
- 单独删除模型会同时删除其请求模式偏好。刷新或重选模型列表时保留仍存在模型的 ID 和有效偏好，只清理被移除模型的关联数据。

## 模型配置

### 模型管理
- 支持为每个提供商添加多个模型
- 每个模型可配置独立参数：
  - `max_tokens` - 最大 Token 数
  - `temperature` - 温度参数
  - `top_p` - Top-p 采样
  - 其他模型特定参数

### 模型分类
- 按提供商分组显示
- 模型与提供商关联存储
- 支持启用/禁用单个模型

### 模型 CRUD
- `add_llm_model` - 添加新模型
- `get_llm_models` - 获取模型列表
- `update_llm_model` - 更新模型配置
- `delete_llm_model` - 删除模型
- `get_models_for_select` - 获取用于选择的模型
- `get_filtered_models_for_select` - 获取过滤后的用于选择的模型

### 模型列表获取
- `fetch_model_list` - 从提供商获取模型列表
- `preview_model_list` - 预览模型列表
- `update_selected_models` - 更新选中的模型

TypeSafe Jev 的模型预览和总管家同步使用同一份清单，包含内置预设和此提供商已保存的自定义模型。同步只补齐缺少的预设，已有模型保留原 ID、名称和能力设置。

OpenAI 提供商可选择 Chat Completions、Responses、Anthropic Messages 或 OpenAI Decisions；Google Gemini 可选择 Google Gemini 或 Gemini Decisions；TypeSafe Jev 使用 Jev System One。使用自定义网关时也按所需协议选择相应的提供商类型。旧版 OpenAI 配置中已选 Jev 或 Gemini 协议的模型会显示「需重选协议」。可在该模型上重选 OpenAI 协议，或在相应提供商下添加模型并更新使用它的设置。

决策模型的接口地址留空时，连接测试、自动审核和群聊调度都使用该提供商的默认地址。模型协议决定请求路径和格式。上游返回 HTTP 错误或无效 JSON 时，AIPP 先遮盖响应正文中的凭据，再截取错误摘要。

---

## 模型切换

### 对话内切换
- 支持在对话中切换模型
- 切换后新消息使用新模型
- 历史消息保留原模型信息

### 对话独立配置
- 不同对话可以使用不同模型
- 对话创建时绑定当前选择的模型

### 无模型回退策略
- 当配置的模型不存在时，禁止自动回退到其他模型
- 直接返回错误信息，在界面上提示用户检查配置
- 确保用户明确知道配置问题所在

---

## 供应商接口差异

### MOSS

在「模型提供商」中选择 MOSS，填写 [MOSS API Key](https://platform.moss.cn/app/api-keys) 或选择保险箱凭据。默认地址为 `https://api.moss.cn/v1/`。点击「下一步」读取当前密钥可用的型号。

勾选所需模型并保存。已有提供商可通过「选择模型」补选。无需另行连接应用。

- **对话**。在助手设置中选择 Nex-N2.6、Kimi K3 或 Kimi K3.1 Pro 后，该助手用所选的 MOSS 模型对话。
- **语音识别**。勾选 `moss-transcribe-diarize-pro` 后，在「设置 → 总管家 → 基础与模型 → 语音模型」中选择并保存该模型，实时协助才会用它转写麦克风录音。

[模型列表接口](https://platform.moss.cn/docs/reference/models/)只返回型号等基本信息。AIPP 按[官方型号](https://platform.moss.cn/docs/models)区分用途。列表只显示已支持的对话和语音识别型号。

### 面壁智能 ModelBest

在「模型提供商」中选择「面壁智能 ModelBest」，确认接口地址（默认 `https://api.modelbest.cn/v1/`），填写 API Key 或从凭据保险箱选择。点击「下一步」获取当前账号的模型列表，勾选需要的模型后完成。已有提供商可以在详情里重新获取模型或手动添加模型 ID。

对话人像图标表示支持面壁的全双工协议，例如 MiniCPM-o-5.5。实时协助改用独立转写，这个标记不能用来判断转写能力。

在「总管家 → 基础与模型」选择「实时协助视觉模型」，保存后即可从私聊启动[实时协助](../08-实时协助.md#入口与模型选择)。可选的「语音模型」支持兼容 OpenAI 音频转写接口的 Whisper、GPT 转写型号，以及能接收 WAV 音频并按要求返回转写文本的对话模型。AIPP 按提供商的服务地址和完整型号，从每日更新的目录补齐输入能力。自建网关和未收录的型号可在「管理模型输入能力」中修正视觉与音频标记。本机手动开启或关闭的选项优先于自动识别，重新获取模型列表后仍生效。打开标记不会改变服务端支持的输入格式。

---

### 订阅额度

在设置的模型提供商列表中打开下列提供商，可查看各窗口的剩余额度和本地时区的重置时间。「更新于」显示上次成功查询的时间。某个窗口没有返回重置时间时，界面会注明。

设置页的额度进度条和聊天标题栏的额度环按各自窗口的剩余百分比着色。剩余 20% 及以上使用当前主题的主色，低于 20% 显示红色。

在聊天标题栏悬停额度图标，或在设置页查看额度详情时，有固定周期和有效重置时间的进度条会显示一条竖虚线。虚线按周期剩余时间每分钟更新一次。色条末端在虚线左侧时，用量已超过按时间均摊的额度，按当前速度可能提前用完。悬停进度条可查看按时间推算的剩余百分比。

Antigravity 的额度在本机缓存 30 分钟。打开提供商详情或显示额度的聊天时，AIPP 优先使用有效缓存，到期后自动查询。当前聊天的整轮对话结束后会立即刷新一次，并从这次查询重新计时。点击设置页的刷新按钮或聊天标题栏的额度图标也可立即查询。Codex、OpenCode Go 和 Cursor 的成功结果缓存 15 分钟，停留在详情页时到期自动刷新，点击刷新按钮可立即查询。

| 提供商 | 显示范围 |
| --- | --- |
| Codex | 当前实例的 Codex app-server 返回的各额度组和窗口，以实际窗口时长命名。 |
| Antigravity | 「本机 Antigravity CLI 额度」按模型组显示本机官方 `agy` 返回的窗口。使用 CLI 已登录的账号，多个提供商实例可能看到同一份数据。需要 agy 1.1.11 或更高版本。 |
| OpenCode Go | 当前 Go API Key 所属订阅的 5 小时、每周、每月窗口，包含在其他客户端产生的消耗。 |
| Cursor | 当前提供商配置的 Key 或浏览器登录账号的账期总额度、Cursor 模型（Auto）、其他模型（API）。只展示 Cursor Dashboard 返回的项目。The X Subscription 另有跨产品的每周共享额度，可在官方用量页查看。[Cursor 用量说明](https://cursor.com/help/models-and-usage/usage-limits) |

### Google Vertex AI

在「设置 → 模型与提供商」点击「+」，选择「Google Vertex AI」，再选择一种认证方式。

| 认证方式 | 需要填写的内容 | 支持的模型 |
| --- | --- | --- |
| API Key | 填入 [Vertex AI Express](https://docs.cloud.google.com/gemini/platform/models/start/express-mode) 的 API Key，无需运行 gcloud 或填写项目、区域。 | Gemini |
| 服务账号 JSON | 在支持凭据保险箱的桌面端导入 Google Cloud 服务账号密钥文件，或选择已有保险箱条目。导入时自动填写空缺的项目 ID，可改为目标项目。AIPP 在本机签名，向 Google 换取访问令牌并在到期前按需刷新。 | Gemini、Claude |
| OAuth | 填入 Google Cloud OAuth 访问令牌，不加 `Bearer` 前缀。例如运行 `gcloud auth print-access-token` 获取令牌。到期后需手动更新。 | Gemini、Claude |

服务账号和 OAuth 需要填写目标项目 ID 和区域。默认区域为 `global`，也可填写对应模型支持的区域，例如 `us-central1`。服务账号需要有目标项目的调用权限。导入文件时，密钥会立即加密保存到本机凭据保险箱，取消配置不会删除条目。默认不同步新导入的密钥，服务账号连接不支持分享码导出。

点击「下一步」从公开目录勾选模型，或添加以 `gemini-`、`claude-` 开头的模型 ID，可包含版本后缀。点「完成」启用提供商。目录暂时不可用时可以重试或手动添加。

AIPP-helper 每天从 [models.dev](https://models.dev/providers/google-vertex/) 更新聊天候选，核对 Google 公布的型号和退役日期。使用 API Key 时列出目录中的全部 Gemini 聊天模型，使用 OAuth 或服务账号时还可选择 Claude。适用的决策模型由客户端另外补充。目录请求不向 helper 发送 Google 凭据、项目 ID 或区域，不验证项目权限，也不会发起推理。

已有的连接默认沿用 OAuth。同一次编辑中，切换认证方式会保留各自的输入和保险箱引用。点击「保存连接」后只应用当前方式。切换至 API Key 后，已添加的 Claude 模型会保留，需切回 OAuth 或服务账号才能调用。刷新候选会保留已有自定义模型。可用区域和模型权限以 Google Cloud 项目实际配置为准。详见 [Google Cloud 区域与端点](https://docs.cloud.google.com/gemini/platform/resources/locations) 和 [Claude 调用说明](https://docs.cloud.google.com/gemini/platform/models/partner-models/claude/use-claude)。

使用 [Gemini Decisions](https://docs.cloud.google.com/gemini/platform/models/capabilities/decisions) 时，在 AIPP 中选择 OAuth 或服务账号，区域填写 `global`。保存连接后刷新模型列表，勾选 **Gemini Decision 2**（`gemini-decision-2`）。如果现有连接使用其他区域，建议单独添加一个 global 连接，以免影响原有模型。

在「AI 与自动化」或「总管家」中将它选为「默认决策 / 审核模型」，工具审核与管家群聊共用这项选择。在「AI 与自动化」中点击「测试决策接口」查看连接结果、耗时和判断概率。与 GPT-6 Luna 一样，决策模型不出现在普通聊天模型列表中。切换到 Express API Key 或其他区域会保留已选模型，调用时会提示重新配置连接。

### OpenCode Go

在提供商列表中选择 **OpenCode Go**，填入 OpenCode Console 的订阅 API Key，获取模型列表并勾选需要的模型，再启用提供商。助手可使用这些模型进行编码对话。模型目录是公开接口，凭据是否有效取决于实际推理请求。

选择模型弹窗只显示模型名称和能力图标。新增模型使用推荐协议，已选模型可在提供商设置中切换协议。Go 文本模型优先使用目录声明的原生协议，菜单将它标为“推荐”。也可显式选择由 OpenCode 网关转换的其他协议。只有一个可用协议时显示只读标签。尚未识别的协议显示“协议待支持”。OpenAI 兼容网关可按模型选择 Chat Completions、Responses 或 Anthropic Messages。

AIPP 使用同步 UUID 派生 Go 专用的会话标识。续聊、工具回传、重试以及在另一台同步设备继续同一会话时沿用该标识。Go 请求需要持久化会话。如果请求准备阶段失败，聊天会显示失败步骤、模型、会话编号和底层原因。参见 [OpenCode Go 接口文档](https://opencode.ai/v2/docs/console/go/)。

在回复下方打开消息信息，可查看输入和输出 token、首 token 耗时（TTFT）、生成速度（TPS），以及网关返回的本次订阅额度扣减、余额扣费和目录价。对话统计按美元汇总已记录的订阅额度扣减。历史回复只展示已记录的数据。[OpenCode 用量和计费字段](https://opencode.ai/v2/docs/console/api/inference/#cost)

### Magpie

Magpie 是本机模型网关。提供商列表里有一项 **Magpie**，和已经配置的其他提供商并列，不会替换它们。先启动 magpie（应用或 `magpie serve`），在这一项里获取模型列表并勾选需要的模型，再启用提供商。

接口地址留空时连接 `127.0.0.1:3425`；如果 `settings.json`（Windows 为用户目录下的 `.config/magpie/settings.json`，设置了 `XDG_CONFIG_HOME` 时用那里的 `magpie/settings.json`）写了 `port`，则用那个端口。填写地址时，末尾的 `/v1` 或 `/v1beta` 会去掉，对话仍按所选协议补上对应路径。获取列表前会请求 `/api/hello`，确认对方是 magpie；网关没启动或地址上不是 magpie 时，错误会写明地址和原因。

模型来自网关的 `/v1/models`，只收录对话模型。图片和视频模型不进入聊天列表。模型标识按网关返回的 `provider/model` 原样发送。四个协议都可以选：Chat Completions、Responses、Anthropic Messages、Google Gemini。网关在上游不支持所选协议时会自行转换。新勾选的模型优先用网关标明的原生协议，并在菜单里标为推荐；没有标明时用 Chat Completions。已经选过的协议会保留。同一次对话的请求带同一个会话标识，供 Magpie 的路由组记录。

模型名称优先使用网关的 `magpie_label`，显示为“模型名 · 提供商名称”或网关提供的路由组标签，便于区分不同来源的同名模型。旧版网关没有该标签时，在显示名称后补上模型 ID 中的来源前缀；没有前缀时使用 `owned_by`。如果没有显示名称则直接显示完整模型 ID；标签仍重名时追加完整模型 ID。已有模型在重新获取列表并确认更新后使用新名称，模型标识和已选协议保持不变。

API Key 留空时发送 `magpie-aipp`，magpie 的用量和请求日志会把这些调用记到 `aipp`。本机网关接受这个标识；通过局域网访问另一台电脑上的网关时，改成那台机器的网关密钥。请求带 `AIPP/<版本>` 的 User-Agent。本机地址不走网络代理。参见 [Magpie 应用接入说明](https://usemagpie.ai/docs/integrate)。

### OpenAI 缓存与会话续接

「网络与代理」中的以下选项保留 OpenAI、Responses 标识，桌面端通过字段标题后的问号悬浮显示中文说明，与其他设置字段一致。目前仅对 OpenAI / OpenAI API 类型且使用 Responses 模式的模型生效。

- **OpenAI Responses 提示词缓存标识**：默认开启，为同一会话发送固定缓存标识。旧模型可用它优化缓存路由；GPT-5.6 及后续型号自动路由，标识可用于区分缓存统计。
- **OpenAI 提示词缓存保留时间**：GPT-5.6 及后续型号在 Responses 模式下发送新版 `prompt_cache_options.ttl`，可选「30 分钟（默认）」和「12 小时」，表示最低缓存寿命。缓存写入费分别为普通输入价格的 1.25 倍和 2.5 倍；读取价格不因时长改变。
- **OpenAI 旧版提示词缓存保留策略**：较早模型以及无法识别版本的自定义模型名称沿用 `prompt_cache_retention`，可选「最长 24 小时」和「内存缓存」。GPT-5.5 / GPT-5.5 Pro 仅支持 24 小时；内存缓存通常闲置 5～10 分钟后失效，最长约 1 小时。现有的旧版配置保留，新版时长独立默认 30 分钟，不把旧值 24h 转换为 12h。
- **OpenAI Responses 服务端会话续接**：默认关闭，使用上一轮响应标识，由服务端保存并衔接历史，减少重复上传。需先关闭缓存标识；历史输入仍参与计费。

关闭缓存标识后不发送上述缓存参数。按实际模型代码中的 GPT 版本选择新版或旧版参数，支持带日期后缀和 `openai/` 命名空间的模型代码；服务商须实现对应能力。请求失败会保留原始错误，不会重试切换参数。新版 TTL 无效时在发送请求前明确报错。参见 [OpenAI 官方缓存指南](https://developers.openai.com/api/docs/guides/prompt-caching#cache-lifetime)。

## GitHub Copilot 集成

GitHub Copilot 集成模块允许用户连接 GitHub Copilot 服务，通过设备流程进行认证。

---

### Copilot 认证

#### GitHub 设备流程认证
- `copilot_api.rs` Copilot API
- `start_github_copilot_device_flow` - 开始 GitHub Copilot 设备流程
- `poll_github_copilot_token` - 轮询 GitHub Copilot 令牌
- 显示用户验证 URL 和设备码
- 用户在浏览器中输入设备码完成验证

#### 设备码过期、取消和令牌保存

`src/hooks/useCopilot.ts` 的默认授权入口使用设备流程。浏览器确认后，`api/copilot_api.rs` 按提供商 ID 把 OAuth 令牌写入 `llm_provider_config` 的 `api_key`。写入失败会返回错误。读取已有凭据和手动输入走 `update_llm_provider_config`。

| 现象 | 处理与复查 |
| --- | --- |
| `authorization_pending` | 继续等待。轮询基础间隔至少 5 秒，遇到 `slow_down` 延长间隔。次数上限按 900 秒除以初始间隔计算，实际耗时会受退避影响 |
| `expired_token`、`access_denied` 或轮询超限 | 本次流程结束。需继续登录时重新申请设备码，确认使用的是目标提供商实例 |
| 浏览器已同意但调用失败 | 依次查本机保存结果、`test_copilot_token_exchange` 和目标型号请求。排查记录不包含令牌或设备码 |
| 在设置中取消授权 | `cancelAuthorization` 尝试停止 LSP，再清空本机该提供商的 `api_key`。这一步不保证远端授权已撤销，也没有取消正在运行的轮询。若两者重叠，待轮询结束后复查保存状态 |

### Copilot LSP 集成

`get_copilot_lsp_status` 在进程不存在时返回未运行、未授权。`check_copilot_status`、`sign_in_initiate`、`sign_in_confirm` 和 `sign_out_copilot` 操作 LSP 会话。遇到「Copilot LSP 未启动」先确认调用的是哪条登录路径，单独检查提供商凭据和令牌交换。

`stop_copilot_lsp` 取出当前进程，尝试发送 `shutdown` 和 `exit` 后终止进程。停止后复查运行状态。设备流程可以独立验证，不能由 LSP 运行状态推断 API 请求已恢复。

---
相关源码:
- `src-tauri/src/api/copilot_api.rs` - Copilot API
- `src-tauri/src/api/copilot_lsp.rs` - Copilot LSP 集成
- `src/hooks/useCopilot.ts` - Copilot Hook

## genai 客户端集成

### 自定义 genai 客户端
- 基于自定义 fork 的 genai 库
- 支持多种模型提供商统一封装
- 流式聊天支持
- 工具调用支持

### ChatRequest 构建
- 系统提示词合并
- 消息历史构建
- 工具配置合并
- ChatOptions 构建（temperature、max_tokens 等）

### 流式响应处理
- ChatStreamEvent 事件流
- Token 计数
- 工具调用检测
- 错误处理与重试

---

## 配置合并

### 配置优先级
- 助手模型配置优先级高于提供商默认配置
- 支持按场景配置覆盖
- 最终合并后的配置传递给 genai 客户端

### 配置验证
- 验证模型是否存在
- 验证提供商配置有效性
- 无回退，缺失直接报错

---

## Provider 分享

### 加密分享
- 支持将 LLM 提供商配置导出为加密分享码
- 使用 AES-256-GCM 加密保护 API Key 等敏感信息
- 分享使用保险箱凭据的提供商时，设置密码后会弹出确认框，列出提供商、接口地址和凭据名称。每次点击「包含 API Key 并生成分享码」，仅授权本次导出。
- 新导出的 v2 分享码每次生成独立随机盐，以 PBKDF2-HMAC-SHA256 派生密钥（60 万次），并使用随机 nonce 加密。
- 分享消息默认包含密码；取消勾选「消息里包含密码」后可以分开发送。
- 新版可用原密码导入旧版 v1 分享码，包括短密码。接收 v2 分享码需要支持 v2 的 AIPP。

### 分享流程
- `export_llm_provider` 导出提供商配置为分享码
- `import_llm_provider` 通过分享码导入提供商配置
- `ShareDialog.tsx` 分享对话框 UI
- 一键复制分享码到剪贴板

---

## 模型相关源码

- `src-tauri/src/api/llm_api.rs` - LLM API
- `src-tauri/src/api/genai_client.rs` - GenAI 客户端封装
- `src-tauri/src/api/ai/config.rs` - AI 配置管理
- `src-tauri/src/utils/share_utils.rs` - 分享加密工具
- `src/hooks/useModels.ts` - 模型管理 Hooks
- `src/hooks/useFilteredModels.ts` - 模型过滤 Hooks
