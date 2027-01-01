<div align="center">

<br/>

<img src="app-icon.png" alt="AIPP" width="88" />

# AIPP

**你的 AI，你的平台，你的规则**

AIPP 是一个本地优先的 AI 工作台。你可以在这里使用多种模型和本机 Agent，让助手在群聊里分工，或按计划在电脑上执行任务。

<br/>

[![Latest Release](https://img.shields.io/github/v/release/xieisabug/AIPP?style=flat-square&label=release&color=18181b&labelColor=27272a)](https://github.com/xieisabug/AIPP/releases/latest)
[![License](https://img.shields.io/badge/license-Apache%202.0-18181b?style=flat-square&labelColor=27272a)](LICENSE)
[![Platforms](https://img.shields.io/badge/platforms-Windows%20%C2%B7%20macOS%20%C2%B7%20Linux%20%C2%B7%20Android-18181b?style=flat-square&labelColor=27272a)](https://github.com/xieisabug/AIPP/releases/latest)

<br/>

[**下载最新版**](https://github.com/xieisabug/AIPP/releases/latest) &nbsp;·&nbsp; [**产品文档**](docs/product/README.md) &nbsp;·&nbsp; [**架构总览**](docs/architecture.md) &nbsp;·&nbsp; [**English**](README_EN.md)

<br/>

</div>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/readme/hero-dark.png" />
  <img alt="旧书市集筹备群里，三个助手分别答复场地、海报和分场预约问题" src="docs/readme/hero-light.png" width="100%" />
</picture>

<sub>截图使用当前桌面界面和示例数据。</sub>

## 快速开始

1. 从 [GitHub Releases](https://github.com/xieisabug/AIPP/releases/latest) 下载对应平台的安装包。
2. 桌面首次引导中，选择检测到的本机 Agent，或填写模型服务商的 API Key。选「躺平」可以让 AIPP 推荐模型，选「专家」可以配置多个来源并选择首页。
3. 按 `Ctrl+Shift+O` 打开聊天。想试试图里的例子，可以打开管家，创建群聊、邀请几位助手，再用 `@所有人` 发出第一条消息。

| Windows | macOS | Linux | Android |
| :---: | :---: | :---: | :---: |
| `.msi` | `.dmg`（Apple Silicon / Intel） | `.AppImage` | `.apk`（arm64） |

## 让管家里的助手分工协作

周六的旧书市集临时改到室内。在管家群里用 `@所有人` 问「每场限 60 人，大家怎么调整？」，策划可以重新安排摊位，设计可以更新路线图，开发助手则在项目里修改报名页。

- **分工与接力**　可以单独找一位助手私聊，也可以在群里点名、引用回复或让成员讨论几轮。助手能相互委托，接手的助手可以直接向你提问、交付结果。
- **保留共识**　把个人偏好留给一个助手，把活动规则记在群里，也可以让所有助手共享。重置上下文后仍能向上翻看旧消息，引用需要的那一条继续聊。
- **跟进未完成的事**　开启主动整理后，管家会回看近期对话，提醒你尚未确认的事项。你可以采纳建议，让助手接着处理。

## 把模型和本机 Agent 用在同一个项目里

接入 OpenAI、Anthropic、DeepSeek、Gemini、Ollama 等模型来源，也能调用本机的 Codex、Claude Code、Cursor、OpenCode、Pi、Kiro、Antigravity，或通过 [ACP](./docs/product/04-模型与提供商/Agent与ACP.md) 连接其他智能体。

在支持规划模式的通道上，可以先看方案、补充要求，再开始执行。对话里能展开文件差异和终端输出，右侧工作区可以查看分支、核对改动、起草提交说明。模型、审批选项和可用命令随通道而异。

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/readme/agent-dark.png" />
  <img alt="开发助手修改报名逻辑，对话显示文件变更和测试命令，右侧显示 Git 工作区" src="docs/readme/agent-light.png" width="100%" />
</picture>

### 提问、预览和导出

- **快捷提问**　按 `Ctrl+Shift+I` 呼出 Ask，粘贴文字或拖入附件。窗口直接显示本轮回答，点「本轮过程」查看工具调用。
- **长对话**　从任意一轮分叉，保留原来的讨论。用 `/compact` 压缩上下文，或在对话信息里查看 Token 和缓存用量。聊天记录可导出为 Markdown、Word、PDF 或 PNG。
- **表格与文档**　聊天表格可以全屏查看、复制选区、导出 Excel 或 CSV。在 Office 预览里选中 Word 段落、Excel 单元格或当前幻灯片，逐处写下修改意见，助手会把修改结果保存为新副本。
- **页面与图表**　用 [Artifact](./docs/product/13-制品预览与执行.md) 预览 HTML、React、Vue 或 Mermaid。让助手准备多个方案后，在对话里切换预览，选定一个并附上修改意见。

## 为助手添加应用和技能

在桌面端打开 **设置 → 能力 → 发现**，可以一起搜索应用和技能，也能按专题浏览。应用负责连接外部服务，技能提供具体做法和参考资料。比如连接飞书后可以让助手查文档，装好 Papercraft 后可以试着做一本立体纸书。

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/readme/capabilities-dark.png" />
  <img alt="桌面能力市场展示 Papercraft、办公协作和开发工具等专题，以及应用和技能排行榜" src="docs/readme/capabilities-light.png" width="100%" />
</picture>

- 在「已安装」检查连接状态和待处理的更新。输入框里键入 `/` 可查找技能。也可以添加自己的 MCP 服务，或安装包含工具和技能的 [GitHub 能力包](./docs/product/05-能力系统.md#能力包)。
- 普通助手可以按连接和技能单独授权。管家模式下，各助手可使用全局启用的能力，工具调用仍按相应规则审核。
- 在「设置 → 插件」更换主题和助手形象，或扩展消息渲染、快捷命令和后台功能。

## 按时间或事件触发工作

| 需要做什么 | 选择哪种方式 |
| --- | --- |
| 每天查看报名表，任一场余位少于 15 个才提醒我 | 用 **AI 任务** 指定助手、时间和接收会话，把判断条件写进任务指令。 |
| 每小时运行脚本，把结果交给已连接的 MCP 工具 | 用 **自动化任务** 编排并授权固定步骤，可设置等待和成功条件，执行时不调用模型。 |
| GitLab 流水线失败时，发来项目、分支和失败作业 | 用 **Webhook** 接收事件。需要连接会员服务，由创建接收地址的那台设备处理，结果发回私聊。 |

[定时任务](./docs/product/09-定时任务.md)在设备上运行。在任务详情里可以逐次查看运行结果、通知状态和失败原因。

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/readme/schedule-dark.png" />
  <img alt="每日检查市集余位的任务详情，包含通知条件、运行记录和本次提醒" src="docs/readme/schedule-light.png" width="100%" />
</picture>

## 数据、凭据与跨设备使用

聊天记录和设置默认保存在本机。使用云端模型或外部工具时，相应请求会发往你配置的服务。

- **凭据保险箱**　助手在工具参数中填写 `<vault:github_token>` 这类占位符。AIPP 核对授权后在执行时替换，返回结果时遮盖凭据。网络请求可按站点授权，本机命令可按会话和凭据授权，本机文件与外部 stdio 程序仍需逐次确认。
- **加密同步**　可以使用 AIPP 会员空间（邀请内测）或[自建同步服务](sync-server)。加密空间在本机加密聊天、配置和选中同步的凭据。请单独保存空间密钥，重置账号密码无法恢复它。旧自建空间需迁移后才能全量加密，独立附件原件不会自动上传。
- **手机与飞书**　[Android 端](./docs/product/17-移动导航与预览.md)可独立聊天，也可扫码配对局域网内的电脑。电脑允许对话后，手机能继续电脑上的聊天和管家私聊，审批留在电脑端。[飞书接入](./docs/product/10-飞书集成.md)支持私聊、群聊绑定和交互卡片，仍属实验功能。

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/readme/vault-dark.png" />
  <img alt="凭据保险箱展示 GitHub Token 的占位符、同步选项和已授权站点" src="docs/readme/vault-light.png" width="100%" />
</picture>

## 让助手看屏、标注和操作

> **v1.12.0 新增**　实时协助支持 Windows，macOS 为实验版，Linux 尚未验证。

在「设置 → 总管家 → 基础与模型」选好视觉模型，从管家私聊左下方的星光指针开启[实时协助](./docs/product/08-实时协助.md)。在 Windows 上默认从主屏开始，助手可以在启动时接入的显示器之间切换。若只想共享一个窗口或一块屏幕，再点星光指针选择「切换共享范围」。输入「圈出余位最少的场次」。配置语音模型后，也可以直接说出指令。

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/readme/assist-dark.png" />
  <img alt="实时协助在预约统计表上圈出上午场的 12 个余位，底部显示回答和共享控制条" src="docs/readme/assist-light.png" width="100%" />
</picture>

共享时，视觉模型会按需收到当前画面和可见控件信息。支持操作的平台默认允许助手在共享范围内使用键鼠。你可以在悬浮条暂停任务或结束共享。macOS 处于实验阶段，Linux 尚未完成验证，Wayland 仅支持看屏。

从 v1.12.0 起，你还可以为同一种 Agent 指定不同的本机配置目录。连接带配套技能的应用时，AIPP 会自动安装这些技能，已有连接也能单独补装。

<details>
<summary><strong>从源码构建、自建同步与技术栈</strong></summary>

<br/>

### 环境要求

Node.js 20.19+ / 22.12+（CI 使用 24）、pnpm 10、Rust stable、`protoc`，以及 [Tauri 2 平台依赖](https://tauri.app/start/prerequisites/)。

```bash
git clone https://github.com/xieisabug/AIPP.git
cd AIPP
pnpm install

pnpm run tauri dev                               # 桌面开发模式
pnpm run package                                 # 打包桌面安装包
pnpm test                                        # 运行前端测试
cargo test --manifest-path src-tauri/Cargo.toml  # 运行后端测试
```

- Cargo 会拉取固定提交的 `rust-genai`，无需手动克隆同级目录。
- 开发 Android 版还需要 Android SDK、NDK 和 JDK 17，参见 [移动端开发指南](AGENTS-mobile.md)。
- 自建服务的部署、空间迁移和换钥见 [同步服务](sync-server)和[会员与加密空间](sync-server/MEMBERS.md)。
- 贡献代码前请阅读 [AGENTS.md](AGENTS.md) 和[架构总览](docs/architecture.md)。

| 层级 | 技术栈 |
| :--- | :--- |
| 桌面与后端 | Rust · Tauri 2 · SQLite（rusqlite）· Tokio |
| 前端与界面 | React 19 · TypeScript · Vite · shadcn/ui · Tailwind CSS v4 |
| AI 与协议 | genai fork · rmcp（MCP）· 原生 Agent 驱动（Codex / Claude Code / Cursor / OpenCode / Pi / Kiro / Antigravity / ACP） |
| 同步与检索 | FastAPI（[`sync-server/`](sync-server)）· chromiumoxide |

</details>

<br/>

## 文档

[产品功能总览](docs/product/README.md) · [实时协助（CUA）](./docs/product/08-实时协助.md) · [首次使用引导](./docs/product/01-首次使用引导.md) · [Agent 与 ACP 集成](./docs/product/04-模型与提供商/Agent与ACP.md) · [AI 管家系统](./docs/product/07-管家系统.md) · [凭据保险箱](./docs/product/22-凭据保险箱.md) · [定时任务](./docs/product/09-定时任务.md) · [能力系统](./docs/product/05-能力系统.md) · [插件系统](./docs/product/14-插件系统.md) · [制品预览与执行](./docs/product/13-制品预览与执行.md) · [数据与同步](./docs/product/25-会员服务与跨设备同步.md)

## 致谢

- 感谢 [Lobe Icons](https://github.com/lobehub/lobe-icons) 提供模型厂商与 Agent 产品的单色图标。ACP 标志来自[协议官方品牌包](https://cdn.agentclientprotocol.com/acp-brand.zip)。
- 管家群聊功能的灵感来自 [DS Bot](https://github.com/Fei-Craft/DS-Bot)。
- 原生 Agent 的通道适配与测试方法参考了 [T3 Code](https://github.com/pingdotgg/t3code)。

---

<div align="center">

基于 [Apache 2.0](LICENSE) 开源 · Built with Rust, React & AI

</div>
