<div align="center">

<br/>

<img src="app-icon.png" alt="AIPP" width="88" />

# AIPP

**Your AI. Your Platform. Your Rules.**

A local-first AI workspace for chatting with models, working with coding agents and running a team of assistants on your desktop.

<br/>

[![Latest Release](https://img.shields.io/github/v/release/xieisabug/AIPP?style=flat-square&label=release&color=18181b&labelColor=27272a)](https://github.com/xieisabug/AIPP/releases/latest)
[![License](https://img.shields.io/badge/license-Apache%202.0-18181b?style=flat-square&labelColor=27272a)](LICENSE)
[![Platforms](https://img.shields.io/badge/platforms-Windows%20%C2%B7%20macOS%20%C2%B7%20Linux%20%C2%B7%20Android-18181b?style=flat-square&labelColor=27272a)](https://github.com/xieisabug/AIPP/releases/latest)

<br/>

[**Download**](https://github.com/xieisabug/AIPP/releases/latest) &nbsp;·&nbsp; [**Documentation**](docs/product/README.md) &nbsp;·&nbsp; [**Architecture**](docs/architecture.md) &nbsp;·&nbsp; [**简体中文**](README.md)

<br/>

</div>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/readme/hero-dark.png" />
  <img alt="Three assistants coordinate the floor plan, poster and booking limits for a book fair in a Butler group chat" src="docs/readme/hero-light.png" width="100%" />
</picture>

<sub>Screenshots show the desktop app with sample data.</sub>

## Quick start

1. [Download the installer](https://github.com/xieisabug/AIPP/releases/latest) for your platform.
2. On desktop, choose a detected local agent or enter your provider’s API key. Use the guided setup to pick models, or switch to expert mode to configure several providers and choose a home screen.
3. Press `Ctrl+Shift+O` to open chat. To try the book fair example, open Butler, create a group with a few assistants and mention everyone with `@所有人`.

| Windows | macOS | Linux | Android |
| :---: | :---: | :---: | :---: |
| `.msi` | `.dmg` (Apple Silicon / Intel) | `.AppImage` | `.apk` (arm64) |

## Bring assistants together in a Butler group chat

Saturday’s used book fair has to move indoors. Tell the group, “We can fit 60 people per session. What needs to change?” One assistant can rework the floor plan, another can update the poster, and a coding agent can change the booking form.

- **Work together.** Message an assistant directly, mention someone in a group, quote a reply, or ask the group to discuss a question over several rounds. Assistants can hand off work and follow up with you directly.
- **Keep decisions in context.** Save a preference for one assistant, share event rules with a group, or make a memory available to everyone. After a context reset, scroll back and quote the message you need.
- **Follow up.** Turn on proactive review to surface loose ends from recent conversations. Accept a suggestion to let the assistant pick up the work.

## Use models and local agents on the same project

Connect OpenAI, Anthropic, DeepSeek, Gemini, Ollama and other providers. AIPP also works with local installations of Codex, Claude Code, Cursor, OpenCode, Pi, Kiro and Antigravity, plus other agents through [ACP](./docs/product/04-模型与提供商/Agent与ACP.md).

With agents that support Plan mode, review the proposal and request changes before execution. Expand file diffs and terminal output in the conversation. The workspace sidebar shows the Git branch and pending changes and lets you draft a commit message. Models, approval options and commands depend on the agent.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/readme/agent-dark.png" />
  <img alt="A coding agent changes the booking logic, with an inline diff, test command and Git workspace" src="docs/readme/agent-light.png" width="100%" />
</picture>

### Work with the results

- **Quick questions.** Press `Ctrl+Shift+I` to open Ask and paste text or drop in a file. Read the current answer, inspect tool calls in the activity view, or open the full conversation to follow up.
- **Long conversations.** Fork a thread to explore another idea, use `/compact` to condense context, and inspect token and cache usage. Export chats to Markdown, Word, PDF or PNG.
- **Tables and Office files.** View tables full screen, copy selected cells, or export to Excel or CSV. In Office preview, attach edits to Word passages, Excel ranges or the current slide. The assistant saves the result as a new copy.
- **Pages and diagrams.** Preview HTML, React, Vue and Mermaid as [Artifacts](./docs/product/13-制品预览与执行.md). Ask for several options, switch between interactive previews, then select one and add feedback.

## Give assistants apps and skills

On desktop, open **Settings → Capabilities → Discover** to search apps and skills together or browse by topic. Apps connect assistants to services. Skills supply instructions and reference material. Connect Feishu to search documents, or try Papercraft to build an interactive pop-up book.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/readme/capabilities-dark.png" />
  <img alt="The Discover page features Papercraft, topic collections and separate rankings for apps and skills" src="docs/readme/capabilities-light.png" width="100%" />
</picture>

- Check connection status and pending updates under Installed. Type `/` in chat to find skills. Add a custom MCP server or install a [GitHub capability bundle](./docs/product/05-能力系统.md#能力包) that includes tools and skills.
- Grant individual connections and skills to regular assistants. In Butler mode, assistants have access to globally enabled capabilities. Tool calls remain subject to the applicable review rules.
- Open Settings → Plugins to change themes and avatars or extend message rendering, shortcuts and background behavior.

## Run work on a schedule or in response to events

| What you want to do | How to set it up |
| --- | --- |
| Check bookings daily and alert me only if either session has fewer than 15 places left. | **AI task** — Choose an assistant, schedule, instructions and destination. |
| Run a script hourly and pass its output to a connected MCP tool. | **Automation** — Review and authorize fixed steps, waits and success conditions. Runs without a model call. |
| Tell me which job failed when a GitLab pipeline breaks. | **Webhook** — Connect to a membership service with Webhook support. The assistant on the device that created the webhook processes the event and sends you a direct message. |

[Scheduled tasks](./docs/product/09-定时任务.md) run on your device. Open the run history to see what was delivered, which runs stayed quiet and why a run failed.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/readme/schedule-dark.png" />
  <img alt="A daily booking check with a notification threshold, run history and the latest alert" src="docs/readme/schedule-light.png" width="100%" />
</picture>

## Data, credentials and devices

Chats and settings stay on your device by default. Requests to cloud models and external tools go to the services you configure.

- **Credential Vault.** Assistants use placeholders such as `<vault:github_token>`. AIPP checks authorization, substitutes the value at execution time and masks it in tool results. Approve network use per site or local command use per credential and session. Local file operations and external stdio programs require approval each time they use a credential.
- **Encrypted sync.** Use an AIPP member space (invite-only beta) or [host your own server](sync-server). Encrypted spaces protect chats, settings and selected credentials on your device before upload. Back up your space key separately. Resetting your password cannot recover it. Migrate older self-hosted spaces to encrypt all synced records. Standalone attachment files are not uploaded automatically.
- **Android and Feishu.** Chat on [Android](./docs/product/17-移动导航与预览.md) or pair your phone with a computer on the same network using a QR code. Once messaging is authorized, continue desktop chats and Butler direct messages on Android. Approvals stay on the computer. The experimental [Feishu integration](./docs/product/10-飞书集成.md) supports direct messages, linked groups and interactive cards.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/readme/vault-dark.png" />
  <img alt="The Credential Vault shows a GitHub token placeholder, sync settings and approved sites" src="docs/readme/vault-light.png" width="100%" />
</picture>

## Ask an assistant to look at your screen

> **New in v1.12.0** — Live assistance is available on Windows, experimental on macOS, and unverified on Linux.

Choose a vision model in the Butler settings. In a direct chat, select the sparkling pointer at the bottom left to start [live assistance](./docs/product/08-实时协助.md). On Windows, sharing starts on the primary display and the assistant can switch between connected displays. To limit sharing to one display or window, select the pointer again and change the sharing scope. Type “Circle the session with the fewest places left.” Configure a speech model to give the same instruction by voice.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/readme/assist-dark.png" />
  <img alt="Live assistance circles the 12 remaining morning places and displays an answer and screen-sharing controls" src="docs/readme/assist-light.png" width="100%" />
</picture>

The vision model receives screenshots and visible control details as needed. On supported systems, mouse and keyboard control within the shared area is enabled by default. Pause the task or end sharing from the floating toolbar. macOS support is experimental. Linux is unverified, and Wayland supports viewing only.

Starting with v1.12.0, you can point separate instances of an agent at different local configuration directories. Connecting an app installs its companion skills automatically. You can add missing skills to an existing connection separately.

<details>
<summary><strong>Build from Source, Self-Hosted Sync & Tech Stack</strong></summary>

<br/>

### Prerequisites

Node.js 20.19+ / 22.12+ (CI uses 24), pnpm 10, Rust stable, `protoc`, and [Tauri 2 prerequisites](https://tauri.app/start/prerequisites/).

```bash
git clone https://github.com/xieisabug/AIPP.git
cd AIPP
pnpm install

pnpm run tauri dev                               # Desktop dev mode
pnpm run package                                 # Build desktop installer
pnpm test                                        # Frontend tests
cargo test --manifest-path src-tauri/Cargo.toml  # Backend tests
```

- Cargo fetches the pinned `rust-genai` fork automatically.
- Android development also requires the Android SDK, NDK and JDK 17. See the [Android guide](AGENTS-mobile.md).
- For deployment, migration and key rotation, see the [sync server](sync-server) and [encrypted spaces](sync-server/MEMBERS.md).
- Before contributing, read [AGENTS.md](AGENTS.md) and the [architecture overview](docs/architecture.md).

| Layer | Stack |
| :--- | :--- |
| Desktop & Backend | Rust · Tauri 2 · SQLite (rusqlite) · Tokio |
| Frontend & UI | React 19 · TypeScript · Vite · shadcn/ui · Tailwind CSS v4 |
| AI & Protocols | genai fork · rmcp (MCP) · Native Agent Drivers (Codex / Claude Code / Cursor / OpenCode / Pi / Kiro / Antigravity / ACP) |
| Sync & Web | FastAPI ([`sync-server/`](sync-server)) · chromiumoxide |

</details>

<br/>

## Documentation

[Product Docs](docs/product/README.md) · [Live Assistance (CUA)](./docs/product/08-实时协助.md) · [First-Run Onboarding](./docs/product/01-首次使用引导.md) · [Agents & ACP](./docs/product/04-模型与提供商/Agent与ACP.md) · [Butler System](./docs/product/07-管家系统.md) · [Credential Vault](./docs/product/22-凭据保险箱.md) · [Scheduled Tasks](./docs/product/09-定时任务.md) · [Capabilities](./docs/product/05-能力系统.md) · [Plugins](./docs/product/14-插件系统.md) · [Artifacts](./docs/product/13-制品预览与执行.md) · [Storage & Sync](./docs/product/25-会员服务与跨设备同步.md)

## Acknowledgments

- Thanks to [Lobe Icons](https://github.com/lobehub/lobe-icons) for the monochrome model provider and agent logos. The ACP mark comes from the [official ACP brand kit](https://cdn.agentclientprotocol.com/acp-brand.zip).
- [DS Bot](https://github.com/Fei-Craft/DS-Bot) inspired the Butler group chat feature.
- [T3 Code](https://github.com/pingdotgg/t3code) informed the design and testing of AIPP’s native agent adapters.

---

<div align="center">

Open-sourced under [Apache 2.0](LICENSE) · Built with Rust, React & AI

</div>
