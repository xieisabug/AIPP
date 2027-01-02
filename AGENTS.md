## Project Overview

AIPP (AI 助手平台) is a cross-platform desktop application built with Tauri 2.0 — Rust backend with SQLite (rusqlite), React 19 + TypeScript + Vite frontend, shadcn/ui + Tailwind CSS v4. It lets users chat with multiple LLMs, execute scripts, manage conversations/artifacts, run scheduled AI tasks, orchestrate work through Butler, and extend functionality through MCP/Skills/Plugins, plus experimental Feishu integration.

- 详细架构（技术栈、窗口列表、前后端目录结构、API 模块、内置 MCP 工具、关键产品面）：[docs/architecture.md](./docs/architecture.md)
- 常见开发任务操作步骤（新增 API/组件/助手类型/表结构）：[docs/development-guide.md](./docs/development-guide.md)
- 跨设备模型设置使用模型代码和 Provider 全局引用。新增包含本地 Provider ID 的配置时，同步更新客户端 `sync/mod.rs` 与服务端 `services/provider_settings.py` 的配置键，校验目标设备能还原本机 ID。协议与旧数据迁移见 [会员服务与跨设备同步](./docs/product/25-会员服务与跨设备同步.md)。
- 测试框架与编写规范：[docs/testing-guidelines.md](./docs/testing-guidelines.md)
- 各功能研发文档：[docs/product/](./docs/product/README.md)（ACP 集成细节见 `docs/product/04-模型与提供商/Agent与ACP.md`）

**应用发版（`vX.Y.Z`）**：按[发版说明与封面流程](./docs/development-guide.md#桌面应用更新说明)核对用户可见改动。每版在 AIPP-helper 按模板写短说明和发布日期（`date.txt`，北京时间 `YYYY-MM-DD`）。每个系列的首发版 `X.Y.0` 另写系列亮点，用 imagegen 根据本系列主题新建专属封面并检查排版。修订版自动沿用本系列首发稿、日期与封面，并汇总截至本版的修订记录。所有素材由 helper 管理，先发布并核验 helper，再发 AIPP。仅准备草稿时不部署。发版前检查桌面与移动端编译条件和构建兼容性。插件发布流程独立。

**升级后弹窗**：仅在升级且本机上次版本与当前版本的主版本号或次版本号变化时，自动展示一次目标系列亮点。必须比较前后两版的 `X.Y`，不能只看目标的第三段是否为 0。例：`1.9.2 → 1.10.3` 弹，`1.10.2 → 1.10.3` 不弹。首次安装、重复打开、降级均不弹。关于页可手动重看系列亮点。

**能力页**（需求 306）：桌面端 `config/capabilities/CapabilitiesConfig` 把应用与技能合并成一个「能力」入口，发现页走 helper `/api/v2`，旧菜单 `mcp-config` / `skills-config` 及其深链接由 `settingsNavigation` 映射过来；移动端仍是 `ConnectedAppsConfig` + `SkillsConfig`。技能列表刷新用 `list_skills`（`scan_skills` 会发 `skills-registry-changed`，监听它再调会死循环）。见 [能力系统](./docs/product/05-能力系统.md)。

**应用连接**：移动端 `ConnectedAppsConfig` 和能力页的应用详情合并内置工具、本地 MCP 与 aipp-helper `/api/apps` 声明目录。目录连接复用 `mcp_server.id`；元数据在 `mcp/apps`，秘密在系统钥匙串，HTTP 传输在 Rust 解析凭据引用。不得将引用当认证头发送、把秘密回填普通配置，或绕过已断开连接的启用约束。现有助手/工具权限继续生效，本期不做账号权限矩阵。应用连接表单通过 `appCompanion.ts` 自动安装全部配套技能，`skill_ids` 走 `install_app_skills`，`plugin_source` 复用能力包安装器。补装不重建连接、不覆盖本机目录、不扩大助手授权。新增目录 MCP 使用 Helper 的 form v2 声明，字段、目标和认证由客户端通用校验。兼容旧目录和连接快照，重配验证成功后才切换，不按应用名扩展校验逻辑。协议与边界见 [应用目录协议](./docs/connected-apps-protocol.md)。

**外部工具授权**：`mcp/tool_grants.rs` 交互会话按本机助手、连接 ID、完整工具名、会话范围及精确参数匹配，工具定义更新时沿用同名授权。独立定时任务仍核对任务和工具定义。普通调用在 `tool_review`、原生调用在 `acp_mcp_bridge/provenance`、定时任务在 `scheduler/gate` 接入。只允许核实后的外部目标，不能给动态入口、内置操作或保险箱授予该权限。仅用户界面可管理规则，助手及主动整理不得扩大授权。见[工具授权](./docs/product/21-工具审核与授权.md#工具授权)。

**普通助手审核方式**：桌面聊天与管家私聊由 `ChatReviewMode` 和 `mcp/chat_review.rs` 管理本机会话覆盖、危险模式与内置 `execute_bash` 整条命令白名单。`ask_ai` 分别登记本机用户输入和管家协作输入，`tool_review` 每次开始审核时读取一次，切换不影响在审、待确认或执行中的请求。管家主会话和联系人私聊只允许会话覆盖。协作按执行会话显式开启的「一直允许」放行，与发起方无关，不继承个人命令白名单。危险模式不写入可同步的助手配置。远程、群聊和无人值守执行不继承。命令授权和外部工具授权分开，执行前复核命令与授权。见[审核方式](./docs/product/21-工具审核与授权.md#工具调用审核方式)。

**插件页**：`PluginCenterConfig` 与应用与工具共用 `config/catalog/` 组件（卡片外壳、筛选、列表行、详情提示条），不要再各写一份。分类按 `plugins/pluginCatalog.ts` 的主分类规则取 9 种 pluginType 之一。「官方」只认 `PluginInstallSource.kind = official`，且只能由 `install_plugin_archive_source` 在重新拉取官方目录并通过 `verify_official_install` 后写入；不得按 code 匹配或信任前端标记。见 [插件系统](./docs/product/14-插件系统.md#插件页插件市场)。

**官方插件发布**：推 `plugins-vX.Y.Z`（批次号，与插件版本无关）打包 `plugin/` 下除 Office 预览外的全部插件，`plugin-<code>-vX.Y.Z` 只打单个插件；两者都只触发 Package official plugins，不触发应用发版（应用是 `vX.Y.Z`）。客户端是否提示更新看 `plugin.json` 的 `version`，必须升版本；依赖新宿主能力时提高 `minAippVersion`，helper 会给旧客户端保留上一版。推完标签还要在 AIPP-helper 跑 `scripts/sync-plugin-release.mjs` 并部署才算发布。脚本式插件用 `scripts/build-script-plugin.mjs` 构建（根目录 TS 7 已无 `outFile`）。见 [插件市场接口要求](./docs/plugin-store-api-requirements.md#发布流程)。

**凭据保险箱（红线）**：个人保险箱在 `sync/personal_vault.rs`（system.db `vault_item`，每个条目一个键一个值，值为 `secrets::seal` 信封，AAD=`pvault:{uuid}`，与连接凭据共用 Vault 密钥、换钥与端到端同步，同步类型 `vault.entry`）。助手在任意工具参数里写 `<vault:键>` 占位符，`execute_tool_by_transport` 统一经 `vault/placeholder.rs::prepare` 审批、替换并在结果里遮盖；内置 `aipp:vault` 只提供 `vault_list` / `vault_request_input` / `vault_http_request`，`butler_tools::inject` 对所有会话类型注入；定时任务（`prepare_scheduled_run_tools`）不注入，`scheduler/gate.rs` 也拒绝经动态加载的调用。三条不可破坏：①任何 Tauri 命令、工具结果、日志、同步明文、存库的工具参数都不包含值或其片段（含掩码尾号）；用户填写走 `vault_submit_input` 直接入库，不经 ask-user 的答案通道；②替换、去向判定、遮盖只在 `vault/placeholder.rs`（工具调用；Shell 命令以 `AIPP_VAULT_<KEY>` 环境变量传值，不把值拼进命令文本）与 `vault/config_ref.rs`（MCP 请求头/环境变量、Provider API Key、内置搜索 `HTTP_SEARCH_API_KEY` 里的 `vault://<uuid>` 引用；内置搜索的去向是实际调用的搜索 API 源站，其余内置命令仍不支持引用）做，新入口必须经过这两处而不是自己读值；Provider 请求必须先经 `prepare_provider_configs` 解析，`create_client_with_config` 对未解析或未确认的引用 fail-closed，Claude Code 不接收保险箱 Key；明文迁移只通过 `vault/migration.rs` 后端扫描与逐项替换，候选命令仅返回配置元数据，不能把明文值给前端；③未授权的使用由用户在审批卡（`vault/approval.rs`）上批准，「总是允许」只能针对网络地点（写入 `allowed_sites`），本机命令可按执行会话和凭据条目在内存中授权至本次应用退出，本机文件、外部 stdio 程序仍按次确认，模型无法写 `allowed_sites`；无人值守（`scheduled_run` 或没有会话）只认这份名单，其余直接失败；配置引用的目标（`config_bindings`）只在设置页保存命令（`add/update_mcp_server`、`add_or_update_aipp_builtin_server`、`update_llm_provider_config`、`update_llm_provider`）或保险箱页「确认」时记录，SuperAdmin 直接写库不算确认。用户批准后的去向不再做额外限制。见 [凭据保险箱](./docs/product/22-凭据保险箱.md)。

分享含保险箱引用的提供商时，设置窗口每次通过应用内确认框确认（`utils/consent.rs`：后端返回确认文案，用户同意后原样传回、与重新生成的文案一致才执行）；`vault/config_ref.rs::export_provider_share` 在确认后读取凭据、核对接口授权并返回加密分享码。授权只对本次导出生效。

提供商分享码由 `utils/share_utils.rs` 统一处理。新导出使用 v2（随机盐、PBKDF2-HMAC-SHA256、AES-256-GCM），导入按版本解密，v1 沿用原密码规则。

**Office 选区与副本**：Office 编辑只在 `office-preview-plugin` 查看器（BetterOffice）里执行。用户把选区交给助手时登记 `office_file_ref`（`db/office_refs.rs`，绑定会话、记 SHA-256），`office_edit`（`aipp:office`，`mcp/builtin_mcp/office.rs`）只认本会话引用号、不接受路径；指纹变化即 `stale_reference`。执行经 `office-edit-request` 由任一窗口认领（`services/officeEditRunner.ts`，隐藏 iframe），结果只写到 `<应用数据>/office_outputs/` 的新副本；手动编辑与另存一律走 `api/office_save.rs` 的临时文件 + 重命名、不覆盖（覆盖须用户二次确认）。不得新增改写原文件或绕过引用号读取文件的入口。见 [对话系统](./docs/product/12-Office文档处理.md#office-选区交给-ai-修改330)。

**桌面管家**：联系人长期私聊、总管家主会话和派发任务会话独立。每个助手只有一条当前私聊（`butler_contact`，按助手查找）；「重置上下文」把旧私聊改为 `butler_contact_archive` 归档（总管家旧主会话仍是 `butler_main`、以 `butler_main_state` 区分当前），SuperAdmin 动作 `assistant.reset_conversation` 按助手 ID 复用联系人或总管家的重开入口，归档会话不参与协作，但管家搜索与助手历史检索可查到并标 `archived`（`reset_butler_contact_conversation`、`db/butler_history.rs`）。谁接手工作谁和用户沟通：受托助手默认在自己的会话里直接交付/提问（`deliver_to=user`），总管家只协调，要求整体汇总时才收回（`deliver_to=sender`）。受托助手可再请协助（有界多层：parent/depth、按工作链 chain 计轮数预算、按助手身份防循环，见 `db/butler_peer.rs`），独立任务也可发起并接收协作回送；停止会实际打断属于该工作的执行（`api/butler_peer.rs` halt_*）。引用回复/续接/任务提问见 `api/butler_work.rs`；助手引用回复是回复首行 `[[QUOTE:原话片段]]`，私聊在前端 `butlerTranscript` 解析定位、群聊在 `finish_turn` 记为 `reply_to`，两端匹配规则须一致（`utils/reply_quote.rs` ↔ `butlerReplyQuote.ts`）。助手间协作须保留发送方和请求归属；团队历史检索只覆盖管家会话。聊天正文的简洁展示与模型工作上下文分别处理。重置历史只预取原始数据，历史气泡按视口挂载。新会话不自动带入重置前结束的任务，晚到的交付仍可承接。总管家和私聊重置用 `conversation.reset_from_uuid` 连接上一段归档，`db/butler_reset_history.rs` 核验归属并按轮分页，`useResetHistory` 和共用列表的 `ResetHistoryPrefix` 在绘制前补偿上翻位移。旧消息不并入当前会话快照，显式引用只带入所选公开正文。管家模式下所有助手（总管家、联系人、受托任务、群成员）与总管家权限一致：直接注入 SuperAdmin、assistant 查询/协作工具与 `schedule_task`，全局启用的 MCP 与 Skills 都可用，默认统一模型审核（普通助手的本机私聊可按上文单独切换），不受原助手 MCP 配置影响、不写回助手配置；新委托走成员协作，旧独立任务仍可交付或停止，只有操作旧任务的工具留在主会话（`templates.rs` 的 `is_butler_main_only_agent_tool`）。普通聊天不继承该权限。见 [管家系统](./docs/product/07-管家系统.md)。

联系人间的 `message_bot` 及主动回信通过 `delivery_mode` 选择排队（默认）、工具结果后的插队或立即打断，投递始终保留协作来源。普通消息默认单向投递，收件时结束跟踪。发送方可用 `watch_completion` 登记完成提醒，接收方用 `reply_to` 主动报告结果，两种方式共用一次回信投递。独立任务收尾只等待已订阅的消息和旧版协作。

**方案比选**：`present_choices` 在原执行会话等待作答。候选文件与完整 Artifact 工程固定为快照，历史、独立窗口和发布均按请求与候选 ID 读取。桌面每次经应用内确认（同 `utils/consent.rs`）后才可在临时副本上用 Bun 安装依赖和运行构建。飞书来源收到桌面作答提示。见[方案比选](./docs/product/13-制品预览与执行.md#方案比选)。

**管家开工提示**：总管家、联系人、任务助手与群成员使用 `report_progress` 说明准备做什么，工具回执后沿既有执行链路继续。按执行会话广播 `butler_progress_summary`，私聊与群成员行以气泡显示上报原话。辅助模型的最新总结在私聊居中显示，在群聊与发言气泡左对齐并标明成员名。最终交付仍由原会话处理。

**管家主动整理**：`proactive/` 使用分会话的巡检与复盘水位线（`delta.rs`），轻巡检由小模型初筛，深度整理与事项唤醒统一作为自主 Agent 运行（`proactive/agent.rs`，支持普通模型无头循环 `unattended_loop.rs` 与原生 Agent `agent_driver::turn::send_turn`），不再限定固定工种；用户可通过 `custom_instructions` 自由引导关注重点。主动专用工具（`proactive_search_history`/`proactive_memory`/`proactive_track`/`proactive_notify`/`proactive_propose`/`proactive_note`）挂在 `aipp:agent` 下仅在 `butler_proactive_run` 会话可见，常规工具与原生 Agent 权限请求均经统一安全审核门禁（`proactive/gate.rs`），未通过绝不挂起而是引导生成建议卡片。采纳建议通过普通对话入口把确认指令与消息回执写入同一事务。夜间队列、双设备执行权与管家飞书自动沿用（`feishu::send_butler_proactive_summary`，不单设飞书接收人）有独立投递边界；跨设备映射沿用事项、会话和消息的同步身份，最终简报在投递设备上生成本地预览。详见[主动整理与关怀](./docs/product/07-管家系统.md#主动整理与关怀)。


管家简洁聊天按实际发生时间排列每次成功上报、问答与预览，普通正文只展示本轮完成时的最后答复。原生通道通过 `db/butler_execution.rs` 记录最终正文边界，执行记录保留完整内容。私聊投影在 `butlerTimeline.ts`，群聊通过成员执行轮次的输入、回复与结束时间定位交互（`butlerGroupResults.tsx`）。恢复实时问答按执行会话和原请求 ID 匹配。

管家跨设备同步见 `sync/butler.rs`。群身份沿用父会话 UUID，公开消息位置、引用和已读记录按稳定身份转换本机编号。只同步已结束的成员轮次，拉取历史不得启动执行。助手自定义形象绑定助手，保留总管家的固定配置键。

**管家 Webhook**：设置 → 总管家 → 外部接入。会员服务 `routes/webhooks.py` 接收事件，`services/webhook_quota.py` 按会员身份计量，设备共用 `sync/notifications.rs` 的 SSE 连接，创建设备 `sync/webhooks/worker.rs` 按通知领取。外部参数不能作为工具授权依据。复用无人值守执行和私聊投递，事件由创建设备执行，`channel_source=webhook` 的隐藏会话和消息参与聊天同步，拉取历史不得触发执行或重复投递。见[外部接入与 Webhook](./docs/product/07-管家系统.md#外部接入与-webhook)。

**管家引用展示**：`preview_message`（Agent 工具，归入协作工具，只在管家非群聊会话注入、免审核）按 `message_id` 或 `work_ref`（`exchange:`/`task:`/`scheduled_run:`）原样展示另一条助手回复，代替转述；模型拿到的只是小回执。句柄由系统在交给模型的地方附上：协作答复首行「引用：」、`<butler_task_result>`/`<butler_scheduled_task_result>` 的 `final_message_id`。可引用范围与管家历史检索一致，工具与界面取数共用 `db/message_preview.rs` + `api/message_preview.rs`。管家定时任务不通知的运行会话以隐藏 `scheduled_run` 保留（每任务最近 20 次，删任务连带删除）供引用。管家简洁聊天直接显示 `preview_file` 的文件内容、`preview_code` 的代码预览与 `ask_user_question` 的问答卡；三者共用 `ButlerInteractionResult` 展示已保存的结果，实时问答由原会话接收。前端卡片 `MessagePreviewToolCall` 是交付结果，简洁聊天也保留（`butlerTranscript`、`McpToolCallRenderer` 的结果类工具白名单）；飞书投递时展开原文。

**管家交付与展示**：交付载体、聊天内展示（preview_file/preview_code/Artifact）与外部渠道限制由 `api/butler_delivery.rs` 按本轮实际注入的工具生成：管家会话在 `compose_conversation_instructions` 追加（原生 Agent 同步进 `native_butler_role`），管家定时任务追加无人值守版（只保留文件交付）。静态模板只写「见文末「交付与展示」」，不要再把工具用法写死进模板。`show_artifact` 是结果类工具，成果卡 `ArtifactToolCall` 在管家简洁聊天与群聊（`butlerGroupResults`）都显示。

管家同步在 `sync/butler.rs` 按稳定身份恢复记忆作用域、消息来源、当前主会话和工作目标。远端目标变更必须使本机旧修订失效。助手 Skill 配置按助手和 Skill 标识同步，提示词参数同时校验所属助手与提示词。

**管家长期记忆**：`butler_memory` 工具 + `db/butler_memory.rs` 单表，范围为助手私有 / 群（本群成员共享）/ 全局。群成员在群里可读本群、全局及自身私有记忆（互不看到其他成员的私有记忆，且群里对私有记忆只读、不可新增/修改/删除，可查自己私聊来源）；群聊信息弹窗仅展示本群与全局记忆。只有本轮用户本人的消息（群里为直接回应用户发言的回复）能写入；协作、派工、续接转达、后台续跑不算。每轮附带的 `<long_term_memory>` 随用户消息入库并逐字回放：首次按相关度在 800 字预算内附带一批（群成员的本群+全局 800 字与个人记忆 400 字独立预算，互不挤压，`initial="true"`，不保证是全部，放不下的提示条数、模型可 recall），之后对照“这次要发出的历史”里模型已经看到的记忆（附带过的记忆块、压缩检查点里的记忆块、本会话 `butler_memory` 工具返回的保存/更正/忘记/查到的结果）只附带新增/更新/删除与相关未看到的记忆；压缩时摘要输入去掉记忆块（`butler_memory::without_memory`），在摘要检查点后面重新首次附带一次当前版本（`CheckpointStore::memory_snapshot`），不在用户消息里整批重带。界面不显示附带了哪些记忆。删除聊天保留记忆，删群删群记忆，删助手删其私有记忆。界面在联系人资料“记忆”页与群聊信息弹框的记忆页。见 `api/butler_memory.rs`。

**定时任务**：一个 `schedule` 字符串（ISO/相对、every、5 段 cron，本机时区，`scheduler/expr.rs`）；UI、`schedule_task` 工具、SuperAdmin `schedule.*` 统一走 `scheduler/service.rs`，不要各自写库。到点先登记运行并推进下一次时间、再做检查（`claim_occurrence`），任何结果都留记录并写明原因，不得静默重试。每次在隐藏 `scheduled_run` 会话里无人值守运行（指令必须自包含），工具调用经 `scheduler/gate.rs`：免审直接执行、其余模型审核（附任务指令为用户意图）、未通过交总管家裁决（`scheduler/escalation.rs`，`<scheduled_task_approval>` + `schedule_task.decide`），rm/删除与需用户批准的 SuperAdmin 动作直接拒绝；不挂起等人。执行助手可以是普通助手（`unattended_loop.rs`）或 Agent 助手（`api/scheduled_task_api/agent.rs` 经 `agent_driver::send_turn` 跑一轮）：两者用同一份 `prepare_scheduled_run_tools` 工具，Agent 的 MCP 调用经桥接走同一准入（`scheduler/agent_run.rs`），智能体自身的权限请求先由它自己的自动审核档过滤、再由 AIPP 审核且未通过直接拒绝；档位规则与「自动审核拦下不转询问」的接管工具见 `agent_driver/unattended.rs`，主动整理共用同一档位表。结果以执行助手身份投递（`scheduler/delivery.rs`，默认执行助手的私聊，投递前写一条 `origin=scheduled_task` 的触发消息保持角色交替，metadata 带 `scheduled_run_id` 保证幂等）。工具审核（`mcp/tool_review.rs`）普遍附带用户意图。见 [定时任务](./docs/product/09-定时任务.md)、[重设计 PRD](./docs/scheduled-task-redesign-prd.md)。

不同定时任务各自启动，同一任务仍在登记事务中排重。普通模型和原生 Agent 共用本次运行的固定操作工具可见性判断，实际执行仍需复核授权。

普通模型对话与无人值守任务共用 `mcp/tool_result.rs`。仅在当前已启用内置 `read_file` 时对发给模型的超长工具结果做预览，存库与界面保留原文。`aipp://tool-output/<消息编号>` 只读当前执行会话的工具输出，不授予本地文件权限。见[文件读取](./docs/product/06-内置工具.md#文件读取)。

**本轮附加上下文入库**：当前时间、外部渠道/插件前缀、工作记录、引用/近期工作、长期记忆用 `<aipp_turn_context>` 接在用户消息正文末尾（附件之后）一起存储，发送内容 == 存储内容，下一轮、工具续写、重新生成都逐字回放（缓存前缀稳定、续写不丢上下文）。工作记录与近期工作和历史里最近一次相同时不重复附带。凡是把用户消息正文给人看或做检索/摘要/标题/转发的地方，都必须先去掉这块：Rust 用 `utils/turn_context.rs` 的 `visible`/`visible_sql`，前端用 `src/utils/turnContext.ts`（两端规则一致：以闭合标签结尾、从第一处“开标签+说明行”算起，用户自己打的标签不算）；界面只显示原话，这块（包括其中的记忆）一律不显示。


**管家群聊**：群聊与联系人同列，用户直接发言，不选接收人或讨论模式。谁来回复：`@成员`/`@所有人` → 引用的原作者 → 单成员 → 调度模型（优先使用默认决策模型，未配置时依次检查小型辅助模型和总管家模型，调用失败如实报错不换模型）；多人同时回复（之后通过读取位置补上彼此的回复）；要求讨论时按轮推进（一轮全部结束后进入下一轮，静默轮/轮数上限/用户插话/停止即结束）；成员回复里的 @ 可持续接力；每条分支完成 10 的倍数轮且还有下一次邀请时，群聊调度模型审核该分支的原始任务和最近 10 次接力，确认循环才暂停给该接收人的交接。成员说话方式（简短、分段、不逐条列点）每轮随 `<group_chat>` 提醒。每个成员在每个群有独立执行会话，输入是聊天记录及可见发言的附件（不含调度字段），私聊与其他群不注入。回复只在仍进行时写入成员会话，停止/移出后的迟到结果不公开，重启不重做。实现见 `db/butler_group.rs`、`api/butler_group*.rs`、`src/components/butler/ButlerGroupChat.tsx`，设计与验收见 [群聊 PRD](./docs/butler-group-prd.md)。飞书群对接（`feishu/group.rs`）：一个飞书群对接一个管家群，入站在 `@` 过滤之前按 `chat_id` 查绑定，只认 `allowed_open_ids`。未绑定群的回复开关仅控制明确 @ 当前机器人 Open ID 的普通发言。首次注册预填群内 @ 权限，对接前由 `feishu/group_permissions.rs` 检查租户实际授权并为当前 App ID 按需补充全群读取，桌面建群另查建群权限；出站由 `butler_group::changed` 唤醒、按群消息本地行号水位线推进，不要另写一条回发链路；群成员会话的提问/审批卡片经 `group::interaction_target` 发到对接群。

飞书群点名（#391）在 `feishu/group_mentions.rs` 按应用、群和操作人管理临时卡片。卡片表单提交和原生消息均走管家群公开消息入口。群消息资源由 `feishu/group_media.rs` 下载并复用桌面附件导入，消息读取权限按需申请。见[飞书集成](./docs/product/10-飞书集成.md)。

飞书同步群的原生「AIPP 群操作」菜单位于 `feishu/group_menu.rs`，子菜单通过消息链接定位到群内卡片。菜单按绑定记录管理，更新与移除时核对卡片链接。重置沿用桌面群重置入口，确认绑定操作人、实际群、绑定代次和成员会话快照。

群名打开成员、记忆和设置弹框（移出、重置、解散都走 `confirmDialog`）。群聊与私聊直接共用 `ChatSidebar` 及其规划、Artifact 和上下文列表，展开状态、收起条、首次自动展开和窄会话区浮层（<720px）都在 `ChatSidebar` 内，场景只供数据与 `toggleRequestVersion`，不要再为某个场景另做开关或布局；群聊侧栏的交付与时间线共用成员交互记录和可见轮次边界，打开和定位必须保留成员执行会话、发布版本和群消息序号。

群成员专用的 `read_group_history` 按当前执行会话和有效成员身份读取入群后的本群公开发言，提供向前分页与原词查询。群成员读取位置以实际输出确认，本地写入输入仍可能遇到通道初始化失败。群聊与管家私聊的显式消息引用向模型提供完整可见正文，一行摘录仅供界面展示。

群聊用户插话绑定发送时正在执行的每位成员。文本优先走活动回合的原生插话接口。Claude Code 按输入 UUID 确认回放，Cursor 按 SDK 回执处理，OpenCode 在同一会话追加 prompt，Kiro 和通用 ACP 使用握手声明的扩展，Antigravity CLI 1.5 起支持并发 prompt，Pi 和 Codex 沿用 steer。接口不可用、追加失败或需要携带附件时立即请求取消，确认原回合结束后在同一成员会话接续。普通模型正在生成时取消请求，已开始的工具在结果返回后带上插话继续。公开答复与检查待处理插话共用事务。排队成员开工时读取最新群消息，按已确认读取位置跳过重复回复。实现见 `db/butler_group/interjection.rs` 和 `api/butler_group_runtime/interjection.rs`。

**聊天界面只有一套**：
- Ask 是普通聊天的精简窗口，复用 `ConversationUI` 和 `useChatInteractions`，保留顶部输入框、快速使用助手默认值与底部操作。Ask 仅展示本轮回答，正文直接铺满内容区，不显示用户消息或消息气泡。思考与执行详情放在 AskWorkspace 的过程页，成果保留在正文。AskTasks 按请求复用审批卡和问答表单，一次仅一项可操作。完整会话仍保留在普通聊天。跨窗口草稿经 `askHandoff.ts` 确认接收后清理，不能覆盖目标草稿。
- 输入框：ChatUI、管家私聊/总管家（经 `ConversationUI`）、Ask、管家群聊都直接用 `src/components/conversation/InputArea.tsx`，输入相关新功能加在这里即全部生效；各场景差异用能力 props 表达（不传 `handleChooseFile` = 不支持附件；`mentionCandidates` 替换 @ 候选，群聊传本群成员与“所有人”；`topChip` 引用条），不要再为某个场景手写输入框。发送语义各场景自理，但发送键约定一致：有内容即发送（含纯附件，回复中可插话/排队），空输入且在回复时为停止，空闲时点击空输入框的发送按钮会发送「继续你的工作」。
- 会话命令共用输入框的菜单和发送处理。普通聊天与管家支持 `/compact`，管家另有 `/reload`。普通模型复用摘要检查点，Agent 走原生压缩；群聊按成员执行会话处理。提示词构建与普通回合共用，入口在 `api/ai_api/context_commands.rs`。
- 消息列表：私聊与群聊共用 `VirtuosoMessageList` + `useMessageListElements`（虚拟化、打开贴底与晚到布局跟随、发送滑动、跳转高亮、最后一轮布局）与 `useScrollManagement`、`ConversationTurnRail`；气泡统一是 `MessageItem`。群聊（`ButlerGroupTranscript.tsx`）通过 `transcriptKey`（消息分属多个成员执行会话）、`mergeAssistantMessages={false}`（不同成员不并气泡）、`renderMessageRow`（发言人/时间分隔/系统提示）、`inlineInteractionItems`（正在输入/成员提问）接入；列表层改进直接作用于两者，不要再为某个场景手写列表或滚动逻辑。发送时上一轮不得重挂载（按轮稳定包裹、合并气泡按首条 id 作 key、重拉复用未变消息对象），发送动画期间的会话事件与发送回执经 `sendMotion.ts` 的 `afterSendMotion` 延到动画结束，保留节点的长会话尾部优先挂载，细节与回归方法见 [滚动性能手册](./docs/chat-scroll-perf-playbook.md)。

**移动端**：移动端（Android）相关的开发任务必须先阅读 [AGENTS-mobile.md](./AGENTS-mobile.md)，其中包含移动端现状、检测机制、导航方案、桌面功能兼容性与改动规范。移动端优化规划见 `docs/mobile-optimization-prd.md`。

**总管家配置管理**：通过现有 SuperAdmin action 管理助手基础资料/复制、通道参数、MCP/Skills、工作区与群名，复用 `assistant_api::management` 应用服务和审计。新建助手默认开启动态 MCP，Skills 由用户或管家按需绑定；复制完整保留来源配置，不应用新建默认值。`mcp_loading_mode_explicit` 让新建或显式设置过模式的助手独立保存加载模式，智能体助手默认动态加载并尊重已保存的开关，旧普通助手继续沿用全局实验开关。动态发现、加载和调用均尊重助手显式禁用（管家统一运行能力除外）。显式配置或继承的 Agent cwd 同时授予 AIPP 内置文件工具路径信任，原生沙箱与审批沿用通道设置；移除当前 cwd 对应工作区须先显式改 cwd。见 [总管家配置管理](./docs/product/07-管家系统.md#通过总管家管理助手配置)。

**助手权限授予**：SuperAdmin 普通通道/工作区动作仅允许不扩大权限的修改。新增可信范围用 `assistant.grant_workspace`，改动 Agent cwd 扩大文件信任范围、放宽沙箱/审批或扩大 Codex workspace-write 目录范围用 `assistant.patch_agent_permissions`；两者是静态用户批准动作，批量与定时入口沿用同一批准边界。批准绑定脱敏的前后权限快照，执行时在助手与 provider 写锁下复核；移除覆盖后的继承变化也参与判断。不要把模型传入的标记当作批准。面向用户的设置界面仍是用户本人操作。

**桌面首次引导**：启动入口、设备本地状态和恢复在 `onboarding/`；`apply_onboarding_config` 统一写入主力助手、轻量/审核模型、首页与管家工作区。按提供商 `api_type` 的共用本机类型表（`is_local_agent_api_type` / `isLocalAgentApiType`）判断智能体，不要复用 `matches_provider` 或 `is_claude_code_provider`；轻量角色允许显式选择通过本机通道验证的具体型号，审核角色只使用可用 API。用户流程见 [首次使用引导](./docs/product/01-首次使用引导.md)，各功能缺少模型时的规则见 [PRD 第 12 节](./docs/first-run-onboarding-prd.md)。

## Essential Build Commands

**GitHub Agent 插件包**（界面名「能力包」，能力页和应用与工具页不出现「插件」二字；「插件」只指设置 → 插件里的 AIPP 插件）：`mcp/apps/bundles` 管理 marketplace、完整包文件、固定提交更新与回退，`AgentPluginsConfig` 在应用详情内展示介绍、应用与 Skills；高级来源管理从添加菜单进入。目录/详情/下载统一请求 aipp-helper `/api/agent-plugins`，客户端不直连 GitHub；helper 随版本发布预解析详情，归档随 helper 发布并流式下发。插件 Skills/commands 使用 `agent_plugin` 来源；HTTP/stdio 连接复用应用凭据链。stdio 必须经 bundles/runtime 的结构化 argv/cwd/环境变量及摘要校验，不能把其 command 标记当 shell 命令运行；MCP 表单请求复用对话审批 UI。与原 JavaScript 插件分离；不能把平台私有连接器 ID 或未适配的宿主扩展标成可用。见 [GitHub 插件包](./docs/product/05-能力系统.md#能力包)。

**genai 依赖**：AIPP 不内嵌 genai 源码，通过 `src-tauri/Cargo.toml` 的 GitHub Git 依赖和固定 `rev` 使用独立 `xieisabug/rust-genai` 仓库。Provider/协议实现与缓存协议补丁在该独立项目维护；AIPP 保留应用配置、持久化与使用策略。更新依赖前先推送库提交，再更新 `rev` 与 `Cargo.lock`，不得提交依赖本机目录的路径配置。

```bash
# Verify frontend changes (includes TypeScript check)
npm run build

# Verify Rust backend changes
cargo build --manifest-path src-tauri/Cargo.toml

# Build complete application
npm run package

# Development mode (not recommended for debugging)
npm run dev

# Run Rust tests
cargo test --manifest-path src-tauri/Cargo.toml
```

**Important**: Frontend debugging should be done through the built application, not through `npm run dev`.

**Important**:

- Rust 编译与测试必须使用默认编译位置。禁止为了绕开占用而切换到其他编译目录、临时 `CARGO_TARGET_DIR`、或任何“另一处”构建输出路径。
- 如果发现已经有别的编译在占用默认编译位置，不要改去别处编译，直接等待占用结束后再继续。
- 不要随意运行 `cargo fmt` 或做与当前任务无关的批量格式化。只有在用户明确要求，或为修复当前改动直接导致的格式/编译问题而必须时，才进行最小范围的格式化，避免 diff 混入无关改动。

- 调试、恢复等独立维护命令放在 `src-tauri/examples/`，用 `cargo run --manifest-path src-tauri/Cargo.toml --example feishu_markdown_debug -- --help` 等命令单独运行。Tauri 会将 `src/bin/` 下的额外可执行文件一起打入桌面安装包。保留 `default-run = "Aipp"`。
- Windows MSI 用 `src-tauri/wix/main.wxs`。升级 Tauri CLI 时对照上游默认模板同步改动，保留 Media 的高压缩设置。语法高亮资源已编进程序，不再作为外置资源分发。

## Key Development Patterns

**原生 Agent 扩展**：Pi/Cursor/OpenCode/Kiro/Antigravity 在 `api/ai/agent_driver/native_agents.rs` 注册，协议适配脚本位于同名目录；Pi 使用 RPC + extension、Cursor 使用官方 Node SDK、OpenCode 使用本机 HTTP/SSE，Kiro V3 与 Antigravity 使用官方原生 ACP（`acp-native.mjs`），身份不与通用 ACP 混用。本机配置目录由 `api/local_agent_dirs.rs` 解析，`agent_dir_*` 仅在本机保存，不参与同步。Antigravity 使用 agy 外部配置，只执行 ACP 握手和模型刷新，不写用户配置或管理登录。Cursor 在 `native_agents_auth.rs` 走 SDK `Cursor.auth.login()`，密钥存 `agent-profiles/cursor/<id>/auth.json`，`CURSOR_API_KEY` 优先。提供商表单的环境检测（Node 安装枚举、CLI/SDK 定位与版本）、最新版本查询与一键更新在 `native_agents_env.rs`，CLI 检测与更新命令都经桥接 `tools.mjs` + `common.mjs` 的 `launchPlan()` 执行，保证显示的路径就是会话实际启动的程序；前端为 `src/components/config/native-agent/`。原生智能体审批：助手级 `pi_approval`/`kiro_autopilot`/`antigravity_mode` 经 wire 进入桥接；助手 `tool_review_mode=auto_model` 时 `queue_permission` 先调用 `tool_review::review_agent_permission`，安全只自动选 `allow_once`，否则才弹卡（带 `review` 原因）并触发提醒。新增驱动复用统一 dispatch、实例归属、scoped MCP 和审批 stores。协议测试使用 `node --test src-tauri/src/api/ai/agent_driver/native_agents/native-agents.test.mjs`；安装与能力边界见 `docs/product/04-模型与提供商/Agent与ACP.md`。

原生 Agent 的普通排队在成功终态清理之后经 `ai_api/native_queue.rs` 派发；私聊输入框的 Pi、Codex 插队绑定活动回合，其余驱动中断后等待同一 actor 的终态。群聊成员插话见上文。当前会话的权限申请复用 InputArea 旁的可折叠面板，背景会话保留弹窗。

管家原生 Agent 的上下文由 `agent_driver/turn.rs` 使用实际选中 MCP 目录构造。新增驱动需核对系统指令入口、普通回合、恢复/压缩后的投递和原生工具调用，用户正文与管家规则保持独立；各协议映射见 [ACP 集成](./docs/product/04-模型与提供商/Agent与ACP.md)。

### Frontend-Backend Communication

```rust
// Backend: Define Tauri command
#[tauri::command]
async fn get_conversation(id: String) -> Result<Conversation, String> {
    // Implementation
}

// Frontend: Call command
import { invoke } from '@tauri-apps/api/core';
const conversation = await invoke('get_conversation', { id: conversationId });
```

### State Management

**Frontend State Management:**

```typescript
// Use domain-specific custom hooks
const { deleteConversation, listConversations } = useConversationManager();
const { models, updateModel } = useModels();
const { assistant, saveAssistant } = useAssistantRuntime();

// New hook patterns for feature management
const { formConfig } = useAssistantFormConfig(assistantType);
const { featureConfig, updateConfig } = useFeatureConfig();

// Hook naming convention: use[Domain][Action/Manager]
// Examples: useConversationEvents, useMessageProcessing, useFileManagement
```

**Backend State Management:**

```rust
// Thread-safe state with Arc<TokioMutex<T>>
struct FeatureConfigState {
    configs: Arc<TokioMutex<Vec<FeatureConfig>>>,
    config_feature_map: Arc<TokioMutex<HashMap<String, HashMap<String, FeatureConfig>>>>,
}

// Always use async-aware locks
let config = state.configs.lock().await;
```

### Component Patterns

-   Prefer shadcn/ui components from `@/components/ui`
-   设计 Dialog 时检查打开后的高度是否稳定。含标签页、异步列表或可展开表单的弹窗应设置固定高度，并按可用视口限高。让正文独立滚动，使标题和操作栏在内容变化时保持原位。
-   **不用原生控件与系统对话框**：下拉用 `ui/select`、勾选用 `ui/checkbox`、单选用 `ui/radio-group`、日期用 `ui/date-picker`、时间用 `ui/time-picker`、取色用 `ui/color-picker`、进度用 `ui/progress`，不写原生 `<select>` / `<input type="checkbox|radio|date|time|color">` / `<progress>`。确认询问用 `confirmDialog()`（`components/common/ConfirmHost.tsx`，App 根已挂载），不用 `window.alert/confirm/prompt` 或 `plugin-dialog` 的 `ask/message/confirm`；需要后端把关的确认走 `utils/consent.rs` + `src/utils/consent.ts` 的 `withConsent`，Rust 不弹 `dialog().message()`。只有选文件/保存文件（`plugin-dialog` 的 `open`/`save`）保留系统面板。
-   Use Radix UI primitives for complex interactions
-   Follow existing component structure and naming conventions
-   Keep complex logic in Rust, UI logic in React
-   Use domain-specific component organization (config/, conversation/, etc.)
-   **Icon 样式规范**：
    -   使用 `lucide-react` 图标组件
    -   图标尺寸使用 `w-full h-full` 或指定尺寸如 `h-4 w-4`
    -   纯图标操作用 `<Button iconLabel="添加助手" …>` 或带 `title` 的 `IconButton`。已有 `size="icon"` 的 Button 也可用 `aria-label` 提供悬浮说明。自定义原生按钮加 `aipp-icon-button` 与 `title`。
    -   操作按钮的 SVG 直接放在按钮内，颜色由主题的 `--icon` 与 `--icon-selected` 控制；实底按钮使用与背景配对的前景色。独立状态图标保留状态语义。
    -   **在自定义容器内**：需要指定颜色类 `text-muted-foreground`
        -   示例：`<ServerCrash className="w-full h-full text-muted-foreground" />`（侧边栏菜单项）

## Development Guidelines

1. **Cross-Platform**: Ensure compatibility across Windows, macOS, and Linux
2. **Performance**: Optimize resource loading, use caching, minimize re-renders
3. **Async Operations**: No blocking operations in Rust, use Tokio runtime
4. **Type Safety**: Maintain TypeScript strict mode and Rust type safety
5. **Error Handling**: Provide meaningful error messages to users
6. **Testing**: Write tests for new functionality, especially AI-related features
7. **Code Organization**: Follow domain-driven structure for both frontend and backend
8. **No Model Fallback**: 当用户配置的模型（如对话总结模型、助手模型等）在数据库中不存在时，禁止自动回退到其他模型。应该直接返回错误信息，在界面上提示用户检查配置，而不是随意选择其他模型执行任务
9. **工作日志**：干活的时候边干活边写工作日志，只要有一定的成果了就要更新一下，方便后续交接。日志文件放在 `tmp/worklog/` 目录下（按主题/分支命名，如 `mobile-optimization.md`），记录：做了什么（文件、关键改动）、验证结果、未完成事项与下一步。

## Failure and Fallback Policy

- **禁止擅自降级**：Codex 必须始终使用 Codex 原生通道，Claude Code 必须始终使用 Claude Code 原生通道。启动、恢复、模型、MCP、权限、进程或协议任一环节失败时，必须立即报错并停止；禁止自动切换到 ACP、其他模型、其他 provider、新会话、无工具模式或任何能力缩减路径。只有用户针对当前需求明确要求某种降级方案时才允许实现。
- **错误必须具体且可追溯**：禁止只返回“运行失败”“会话已停止”“未知错误”等笼统文案。用户可见错误与持久化错误必须包含原始失败环节和底层原因；进程型通道还应捕获并记录 stderr、退出状态或协议错误，并附带可关联的 conversation/session/run 标识。若底层没有提供原因，必须明确指出缺失的是哪一层诊断信息以及为何缺失，不能用泛化文案覆盖。

## Testing Changes

Always verify both frontend and backend changes:

```bash
# Check TypeScript
npm run build

# Check Rust
cargo check --manifest-path src-tauri/Cargo.toml

# Run Rust tests，When running Rust tests, please run them with precise, minimal scope—for example, by method or by file.
cargo test --manifest-path src-tauri/Cargo.toml [test_name]
```

红线与规范（完整版见 [docs/testing-guidelines.md](./docs/testing-guidelines.md)）：

- 所有后端测试必须使用**内存数据库**（`Connection::open_in_memory()`），禁止在测试中使用文件路径
- 测试按功能域分文件：源文件名 + `_tests.rs`（后端）/ `.test.tsx`（前端），前端测试与源文件同级放置
- 测试函数命名: `test_[功能]_[场景]` (Rust) / `should [行为] when [条件]` (TS)

### Validation runner note

- In this environment, `powershell` **sync-mode** is unreliable for long-running validation commands: even a single `cargo`/`npm` build or test can finish in the child process while the parent `pwsh` stays open, making the shell look hung and hiding completion/output.
- For repository validation (`cargo build`, `cargo test`, `npm run build`, `npm run test`), treat **async mode with explicit `read_powershell` output reads as mandatory**. Do not use sync mode for these commands.
- Run **exactly one validation command per shell**. Do not chain validation commands with `&&` or start the next validation before the previous shell has been fully read/stopped.
- When launching async validation, append an explicit completion marker such as `; Write-Host "__AIPP_DONE__:$LASTEXITCODE"` and keep reading until that marker appears. Do not infer completion from the `pwsh` process state alone, because async sessions stay alive after the child process exits.
- If a validation shell appears stuck and no `cargo`/`npm` child process remains, stop that shell and rerun with an explicit completion marker.

### Chat scroll perf reproduction

长对话滚动卡顿/跳动问题的复现与调试，统一走内置 ChatUIWindow 自跑 harness（`AIPP_CHAT_SCROLL_PERF_*` 环境变量），完整方法、命令与结果字段说明见 [docs/chat-scroll-perf-playbook.md](./docs/chat-scroll-perf-playbook.md)。

## Documentation Sync Guidelines

- When a user-facing feature changes, update the matching file under `docs/product/` in the same task when practical.
- Keep `docs/product/README.md` aligned with the actual set of product docs and major user-visible features.
- 架构、开发任务、测试规范的细节分别维护在 `docs/architecture.md`、`docs/development-guide.md`、`docs/testing-guidelines.md`；改动对应内容时同步更新这些文件，`AGENTS.md` 只保留规范红线与索引。
- Keep this `AGENTS.md` aligned with major architecture/product-surface changes that affect future engineering tasks, especially Butler, Feishu, export formats, scheduling model, and Skills behavior.

声明式 HTTP 应用沿用目录、连接凭据、工具审核与 MCP 工具表。具体服务商的接口、输入 schema 和创建密钥链接由 helper 发布。客户端只在 `mcp/apps/declarative.rs` 解释安装快照；协议与升级见 [应用目录协议](./docs/connected-apps-protocol.md)。
