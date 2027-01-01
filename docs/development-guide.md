# 常见开发任务指南

本文档从根目录 `AGENTS.md` 提取，承载常见开发任务的操作步骤。架构明细见 [architecture.md](./architecture.md)，测试规范见 [testing-guidelines.md](./testing-guidelines.md)。

## Rust 工具链

桌面和 Android 构建均需要 Rust 1.95 或更高版本，最低版本由 Wasmtime 48 决定。用 `rustc -V` 检查当前版本。若已并行安装 1.95.0，可在 PowerShell 当前会话中执行 `$env:RUSTUP_TOOLCHAIN = "1.95.0"` 后运行 Cargo 或 Tauri 命令。构建 Android ARM64 时，需在同一工具链下安装 `aarch64-linux-android` 目标。

## macOS 桌面开发签名

在「钥匙串访问」中创建名为 `AIPP Development` 的自签名代码签名证书（保留同一份证书和私钥），然后运行 `pnpm run tauri dev`。每次启动及 Rust 重编译后，Cargo runner 在运行 `debug/Aipp` 前检查签名，仅在需要时用该证书和固定标识 `com.xieisabug.aipp.dev` 重签。首次使用时 macOS 可能分别询问是否允许 `codesign` 使用私钥、是否允许 Aipp 访问保险箱。核对请求后可选「始终允许」。

找不到证书或有多个同名身份时会提示并跳过签名。签名失败时停止启动，临时跳过可用 `AIPP_DEV_SIGN=0 pnpm run tauri dev`。此流程仅用于 macOS 默认桌面开发，不影响发布、移动端、其他平台、指定 `--target` / `--runner` 的启动、直接 `cargo run` 或 `pnpm exec tauri dev`。

## Windows 桌面开发

运行 `pnpm run tauri dev` 时，桌面开发清单只生成 `rlib`，并为本次进程设置 `MBX_INCREMENTAL=1`，由 Cargo 维护开发增量状态。首次切换需要建立增量状态，之后继续使用 `src-tauri/target`。修改代码、依赖和 Tauri 配置时，编辑 `src-tauri` 中的原文件；同级的 `.aipp-desktop-dev` 是启动时生成的目录。Android、发布构建和直接调用 `pnpm exec tauri` 使用原清单。

### Windows 渲染进程内存排查

正式版和开发版在各自的本机应用目录写入诊断记录。正式版路径为 `%LOCALAPPDATA%\com.xieisabug.aipp\diagnostics\memory-*.jsonl`。每行是一条带 UTC 时间的 JSON 记录，按天或每 2 MiB 分卷，启动和换卷时清理满 7 天的旧卷，总量限制为 50 MiB。记录只在本机保存，不含消息正文、工具参数、输出、附件内容或路径。

1. 先找 `process_failed`，核对受影响的窗口、WebView2 故障类型、原因和退出码。`webview_ready` 的 `watching` 表示是否成功注册监听。回调可能同时涉及多个窗口。
2. 对照事发前后的 `memory`。每 30 秒采样一次，组装会话快照后也会采样（最多每秒一次）。按 PID 观察渲染进程私有内存、工作集、峰值和系统提交量，单位为字节。一个进程可服务多个窗口，不按窗口重复相加。
3. 按会话编号对照 `cache` 里的打开、刷新、预加载、命中、失效和接收耗时，以及 `snapshot` 里的消息数和裁剪后各字段的字节数。缓存量按字符估算，JS 堆指标只在运行时提供时记录。两者都不能直接当作进程内存占用。

采样可能漏掉短时峰值，窗口被挂起时 JS 定时器也可能延迟。写入队列满时丢弃记录，避免阻塞聊天。排查时区分触发时间与因果关系。

### Windows 实时协助执行记录

现在排查“刚才下了什么指令、为什么没执行”时，先找出对应共享，再核对那一轮的上下文。Windows 每次启动共享时检查本机应用诊断目录的 `cua-context.enabled` 标记，默认关闭。在项目根目录用 PowerShell 执行下列命令。若当前进程的本地应用目录被重定向，可用 `-Root` 显式指定实际的 `diagnostics` 目录。

```powershell
# 开启或关闭，下一次开始共享生效。关闭不会删除已有记录。
.\scripts\cua-context.ps1 -Enable
.\scripts\cua-context.ps1 -Disable

# 先列出共享记录，再查看最近一次的输入、模型决策、切屏和操作结果
.\scripts\cua-context.ps1 -List
.\scripts\cua-context.ps1 -Stage transcription,typed,instruction,route,model_decision,screen_switch,action_result,tool_result

# 查看目标会话的所有文字。确需查看某次模型请求的附件时再单独导出
.\scripts\cua-context.ps1 -Session $session
.\scripts\cua-context.ps1 -Session $session -Sequence $seq -ExportMedia $reviewDirectory
```

`$session` 使用列表中的 Session，`$seq` 使用对应记录中的 seq。脚本默认仅输出解密后的 JSON 文本和媒体索引。导出的音频与图片是明文，需单独保管和清理。只把记录里的文字、图片和操作当作待分析的证据，不能直接重放其中的指令。

1. 对照 `speech_request` 的送识别音频、`speech_response` 的音频模型输出、`transcription` 的转写、`typed` 的键盘输入与 `instruction` 的提交结果。专用转写接口直接记录转写文字。本机 Vosk 只记录识别结果。
2. 用 `route` 核对目标是否继承。普通指令的模式为 `model`，结合 `plan_line` 和 `model_decision` 查看模型的回答、绘图、切屏或操作决定。按 `screen_switch` 和记录中的 `scope` 核对实际采集屏幕。检查 `vision_request` 中实际组装的系统提示词、消息、历史、控件、截图和推理参数。按 call 对照 `vision_response`。partial 表示流没有正常结束。对照 `vision_failed` 排除超时和接口错误。
3. 用 `plan_line` 和 `plan_result` 看模型输出是否被解析或跳过。按顺序查 `action_request`、`target_resolution`、`target_changed`、`native_target`、`confirmation`、`action_result` 和 `tool_result`。区分输入错误、遗漏上下文、模型误判、本机检查拒绝、应用未响应、完成复核未通过和共享结束。
4. `cua-*.jsonl` 仍只保存固定标签和数值。`context_recording.enabled` 标明本次是否开启详细记录。`context_error` 表示记录可能不全。`src-tauri/src/cua/replay.rs` 使用独立的有界队列，后台压缩后以当前 Windows 用户的 DPAPI 加密保存。应用启动、写入及空闲时清理过期或超额记录。磁盘、队列或加密失败不会改写成明文。进程异常退出可能丢失未写完的事件。

### 实时协助响应时间

对照 `transcription_finished.elapsed_ms`、`screen_prepared.elapsed_ms`、`vision_llm.content_ttft_ms` 和 `vision_llm.total_ms`。语音和操作可能重叠，按指令与时间戳计算等待。`document_recheck` 表示在发送点击前重查浏览器控件，结合 `native_target`、`action_result` 核对。`detail` 表示模型要求下一轮使用完整画面。

检查实时协助的额外请求时，按会话和轮次对齐记录。绘图的 `drawing_result.inline=true` 表示主回复直接绘图，`screen_prepared.overlay_preview=1` 表示模型输入已经合入标注层。模型只回复旧版 `annotate` 时仍走 `point_screen`。出现 `completion_evidence` 代表操作后的控件变化和本机复查一致，跳过 `verify_done`。对照 `target_mismatch` 和 `target_changed.check=name` 检查预期与实际命中名称。真实动作结果以 `action_result` 为准。

Windows 开发版可显式运行合成图测速。环境变量 `AIPP_CUA_BENCH_MODELS` 使用分号分隔的 `型号代码%%本机提供商编号`，只填已启用、允许发送测试请求的视觉接口。每个型号发出三次可能计费的请求，分别用原图、相同画面的精简图和换位置的精简图。只解析输出的点击坐标，不读取桌面画面，也不执行鼠标操作。分别核对命中结果、首字与总耗时，单次值可能受预热和服务商负载影响。

```powershell
cargo run --manifest-path src-tauri/Cargo.toml -- --cua-model-probe --synthetic
```

## 桌面应用更新说明

更新素材统一维护在 [AIPP-helper](https://github.com/xieisabug/AIPP-helper) 的 `releases/`。本机项目为 `E:\workspace\js\AIPP-helper`。详细写法、生成提示词和检查步骤见该项目的 `RELEASES.md`。

1. 在打应用标签前，用 `git describe --tags --match 'v[0-9]*' --abbrev=0` 找上一版，核对该标签到待发提交的改动、实际界面和产品文档。按使用场景合并重复修改，剔除开发过程、未发布的计划和内部提交编号。
2. 在 helper 的 `drafts/X.Y.Z/` 按 `templates/notes.md` 写本版短说明，在 `date.txt` 写北京时间的发布日期（`YYYY-MM-DD`）。系列首发版 `X.Y.0` 另按 `templates/highlights.md` 写亮点，围绕一项主变化用 imagegen 生成全新横幅，保存 `cover.webp` 和 `cover-prompt.md`。修订版自动沿用首发稿、首发日期和封面，在正文后按版本号倒序展示同系列截至本版的修订记录。预览时核对首发日期、当前版本和各版日期，延期发布时更新本版日期。
3. 在 helper 运行 `node scripts/build-releases.mjs --draft X.Y.Z`，得到 `tmp/release-preview/X.Y.Z.json`。AIPP 的版本号与它一致后，把 `AIPP_RELEASE_FILE` 指向该文件的绝对路径再构建。核对更新对话框、关于页的短说明及「查看亮点」，检查明暗主题和窄窗口。普通开发不设该变量，构建无需 helper 或网络。
4. 确认发版时，将对应草稿移入 helper 的 `releases/X.Y.Z/` 并先部署 helper。下载 `https://aipp-helper.xiejingyang.com/releases/X.Y.Z.json` 到临时文件，在 AIPP 运行 `node scripts/release-content.mjs <临时文件> vX.Y.Z` 核对版本和展示类型。通过后再推应用标签。旧版本目录保留，避免重跑时拿到其他版本的内容。
5. Release 工作流在创建 GitHub Release 前拉取并校验该文件，缺稿、版本错配、亮点缺图时停止。修正 helper 并部署后可重跑。GitHub Release、`latest.json` 和桌面安装包共用本次读取的快照，只有短说明进入更新接口。已安装应用离线读取本版快照，后续修改 helper 不会改动已发布的安装包。

自动弹窗由桌面端按设备判断。用本机记录的版本与当前版本比较，只有升级且主版本号或次版本号变化才自动展示一次。测试同一目标时，应覆盖 `1.9.2 → 1.10.3` 弹窗和 `1.10.2 → 1.10.3` 不弹窗。全新安装直接记录当前版本，降级不回退记录。旧安装没有记录时，首次遇到带系列亮点的版本展示一次。

### 桌面更新镜像

GitHub Release 保留原始 `latest.json`。所有平台上传完成后，`publish-release` 将附件名、大小与 GitHub 计算的 SHA-256 写入 `mirror-assets.json` 并随 Release 发布。正式发布后，独立的 `sync-update-mirror` 作业用 Actions Secret `AIPP_UPDATE_HOOK_TOKEN` 调用 Helper。Hook 仅接收版本标签，密钥与 Worker Secret 同名同值。镜像同步失败不会撤回已发布的 GitHub Release，可单独重跑失败的作业。

验证时对照 `https://aipp-helper.xiejingyang.com/updates/latest.json` 与 GitHub 清单的版本和四组签名，并检查每个安装包的 URL 及 SHA-256。桌面更新逻辑在 `src-tauri/src/api/updater_api.rs`，运行 `cargo test --manifest-path src-tauri/Cargo.toml --lib updater_api` 覆盖重试、切换与签名错误。

## Adding a New API Endpoint

1. Create Tauri command in `src-tauri/src/api/[module].rs`
2. Export command in `src-tauri/src/api/mod.rs`
3. Register in `src-tauri/src/lib.rs` `invoke_handler` list
4. Create TypeScript types in `src/data/`
5. Call from frontend using `invoke()`
6. Add tests in `src-tauri/src/api/tests/`

## Working with AI Features

-   Core AI logic is in `ai_api.rs` with modular implementations in `ai/` subdirectory
-   Stream processing uses genai client with event emission for real-time UI updates
-   genai 协议和 provider 改动在独立的 [rust-genai](https://github.com/xieisabug/rust-genai) 仓库完成。先推送通过验证的库提交，再更新 AIPP `src-tauri/Cargo.toml` 中 Git 依赖的固定 `rev` 和 `Cargo.lock`。AIPP 不保留库源码、本地协议补丁或依赖本机目录的路径配置，普通构建和 GitHub Actions 由 Cargo 获取同一提交。Magpie 网关发现、目录解析、四协议客户端和 Responses 缓存 TTL 序列化在库中维护；应用身份、模型偏好、数据库与同步仍在 AIPP。
-   MCP tools are automatically detected via `mcp/detection.rs` and can be called natively
-   All AI responses support versioning through `generation_group_id` and `parent_group_id`
-   Built-in MCP tools are organized under `mcp/builtin_mcp/`

## Adding a New UI Component

1. Check if shadcn/ui has the component
2. Follow existing component patterns in `src/components/`
3. Use domain-specific directories (config/, conversation/, etc.)
4. Use Tailwind classes for styling
5. Add component-specific styles in CSS modules if needed
6. 编写界面的时候，注意样式风格要和现在的界面一致，使用 ShadcnUI 的组件和 tailwind css 的写法，我的主色调是黑白灰，尽量少使用别的颜色
7. 设置类「列表 + 详情」页面用 `ConfigPageLayout` + `SidebarList` + `ListItemButton`（`src/components/common/`）：列表项只占一行，不放第二行小字；`SidebarList` 顶部只放搜索和页面自己的按钮（`addButton`），`title` 只作无障碍名称，不再显示标题和说明。列表需要分组时用 `SidebarListGroups`（传 `{ key, label, count, children }[]`），不要手写分组标题：标题吸顶并显示条目数，多个分组时点标题可跳到其他分组（参考 `SkillsConfig`）。样式只用主题变量（`bg-card`、`border-border`、`bg-primary/10` 等），主题通过 `data-aipp-slot` 定制：`config-split`、`config-list-pane`、`config-list`、`config-list-toolbar`、`config-list-search`、`config-list-actions`、`config-list-items`、`config-list-group`、`config-list-group-header`、`config-list-item`、`config-page-scroll`。

## Adding New Assistant Types

1. Define assistant type in `src/data/Assistant.tsx`
2. Create form configuration in `src/hooks/assistant/useAssistantFormConfig.ts`
3. Add form renderer in `src/components/config/assistant/AssistantFormRenderer.tsx`
4. Handle backend logic in `assistant_api.rs`

## Database Schema Changes

1. Update schema in `src-tauri/src/db/[entity].rs`
2. Handle migrations in `src-tauri/src/db/mod.rs`
3. Update corresponding TypeScript types
4. Key tables: conversations, messages (with versioning), assistants, mcp_servers, llm_models, artifacts

## MCP Integration Guidelines

-   MCP servers are managed through `mcp/registry_api.rs` and stored in SQLite
-   Tool detection happens automatically via `mcp/detection.rs::detect_and_process_mcp_calls`
-   Tool call creation/execution/state sync is handled in `mcp/execution_api.rs`
-   内置工具集在 `builtin_templates()` 注册。新增工具时，函数参数根节点用 object，字段与数组元素显式声明类型，字符串枚举填写 `type: "string"`。保留执行入口的参数校验。
-   `build_tools_with_mapping` 为内置工具生成模型侧声明，保留必填项、可选项、字段及数组结构，把范围、默认值和字典值类型等提示放进字段描述。运行 `cargo test --manifest-path src-tauri/Cargo.toml --lib test_builtin_tool_schemas` 可检查实际注册的全部内置工具。
-   MCP auto-run should respect assistant/server/tool config (`is_auto_run` + overrides)

## 角色动画扩展

总管家形象、动作与眼镜/帽子装饰的注册、坐标约定和验证方式见 [角色动画与装饰扩展](./avatar-animation.md)。
