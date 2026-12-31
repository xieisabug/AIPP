# 应用目录协议 v1

本期覆盖 #290–293 的连接核心。用户明确暂不做账号级权限矩阵，复用助手服务器授权、工具开关及已有执行审核。Skill Server 为独立仓库 `AIPP-helper`，客户端不维护第二份外部应用列表。

## MCP 连接表单 v2

桌面端在首页、分页和详情请求中携带 `mcp_form=2`，继续发送旧能力参数以兼容旧 Helper。目录外层协议版本不变。Helper 以版本和 ETag 隔离新旧结果。未声明 v2 的客户端只收到有旧版映射的条目。新客户端仍可读取无 form 的旧目录和安装快照。旧地址类型只供兼容。

`form.version=2` 的字段沿用 `fields`，输入值按字段键以字符串提交。表单只描述数据，无脚本、任意命令和通用字符串插值。AIPP 从本地已验证的定义重新选择认证方式、过滤隐藏字段、检查限制并计算目标。提交附带的版本、表单、连接声明、字段和预览地址只用于比对。配置值与凭据不发送给 Helper。

| endpoint.kind | 地址规则 |
| --- | --- |
| fixed | 使用 connection.url |
| full | 使用 field 指向的 url 必填项，可指定路径 suffix |
| base | 为 url 追加 suffix，保留部署子路径，已有完整后缀时不再追加 |
| template | 文本仅填入一个完整的子域标签或路径段，占位符为 {value} |
| region | 用 select 值从 choices 选择固定 URL |

字段支持 text、password、url、number、boolean、select、multiselect、textarea。多选值用逗号分隔，布尔值用 true 或 false。visible_when 只可引用始终可见的非秘密字段。form.rules 按键设置 placeholder、help_url、min_length、max_length、min、max、pattern。正则由 Rust 限制长度和编译大小并做全值匹配。只允许声明的 HTTP 请求头、查询参数、OAuth 客户端字段、本机 MCP_ 环境变量和非秘密命名参数。密钥不允许默认值、回显或进入启动参数。form.alternatives 可列出其他认证方式，每项有自己的 method、label、connection、fields、rules，共用 endpoint。切换时清空旧输入。

已有 HTTP 连接可在管理中选择「使用最新连接表单」。正常重配使用原快照，已有凭据不会自动送往新地址。先完成授权和工具发现，再以同一连接 ID 在事务中替换定义、配置、凭据引用和能力列表。取消、验证失败或旧状态已变化时放弃候选。新凭据使用独立的加密记录，事务失败时清理，旧记录在提交后清理。变更目标、认证身份或配置时关闭已授予的助手访问与自动执行、清除工具许可。OAuth 重新登录无法证明是同一账号，按换账号处理。单独重命名及普通工具刷新保留授权。用户手动停用的连接重配成功后仍停用。

## 本机 MCP

桌面端通过 `local_mcp=1` 请求支持本机安装的首页、分页和详情。旧客户端保留原能力包入口。目录按 `plugin_source` 合并同源条目，旧连接仍沿用原身份和授权。应用声明使用 `connection.transport=local_mcp`、`auth=none`、可选的 v2 字段和 `connection.local_mcp`，包含 package、version、integrity、node_min、targets。仅支持 npm 官方源、精确版本、SHA-512 SRI 和不依赖额外安装步骤的单入口 Node 包。

用户选择「连接」后检测本机平台、Node.js 版本和已有连接。确认安装前显示包名、版本、来源和本机执行提示。确认绑定应用、发布方和安装声明。下载、完整性校验、解包和 MCP 工具发现通过后保存为 stdio 连接。归档与安装凭据仅存本设备；其他设备须重新配置。每次启动从已校验归档生成独立临时工作目录，调用沿用现有助手授权、工具开关与审批。断开后禁止新调用，保留已安装的技能和本地文件。

剪映电脑版支持 Windows x64、macOS Intel 与 Apple Silicon。安装并连接时自动安装配套技能，可在助手设置启用。连接后的「验证草稿查询」由用户手动触发，可能启动剪映，只调用该连接的 list_projects 并显示查询状态或数量，不写入对话。复测工具发现时将 `AIPP_JIANYING_ARCHIVE` 指向固定版本的 npm tgz，并运行 `cargo test --manifest-path src-tauri/Cargo.toml --lib mcp::apps::local_mcp::tests -- --include-ignored`。

## 远程 MCP 查询参数凭据

桌面端在 `/api/apps`、`/api/apps/page`、`/api/apps/:id` 和 `/api/v2` 首页及分页请求中声明 `mcp_query=1`。helper 按字段是否含 `query_param` 过滤整个条目。未声明能力时，搜索和首页不包含该应用，直取详情返回 404。目录版本和 ETag 区分能力组合，翻页时版本不一致返回 409。

以[高德地图 MCP](https://lbs.amap.com/api/mcp-server/gettingstarted) 的连接字段为例，目录只发布以下声明。

```json
{
  "connection": { "transport": "http", "auth": "fields", "url": "https://mcp.amap.com/mcp" },
  "fields": [
    { "key": "api_key", "label": "高德 Key", "kind": "password", "required": true, "secret": true, "query_param": "key" }
  ]
}
```

旧协议的查询字段必须是秘密文本或密码字段。v2 也可绑定非秘密选项。查询字段不能同时绑定请求头或前缀，秘密字段不能有默认值。参数名在条目内唯一，仅支持英文字母、数字和 `-._~`。端点必须是无用户信息、查询串和片段的公共 HTTPS 地址。普通配置只保存公共地址、字段定义、非秘密配置和凭据引用。参数名和值一起保存在加密连接凭据中，按连接身份及精确端点解析。

验证连接、发现工具、调用和会话维护均由 Rust 在发送前编码参数。工具参数只进入 MCP 消息体。客户端不跟随重定向，在交给 MCP 库前清理响应中的原值及 URL 编码值。服务返回 HTTP 401 或 403 时提示重新填写凭据。服务商能读取请求地址，上架前需确认其日志处理方式。

## 数据来源与接口

- `GET /api/apps` 返回 `{schema_version:1, version, apps:[...]}`；`GET /api/apps/:id` 返回 `{schema_version:1, app:{...}}` 单项详情。
- 保留 `/api/skills` 与 `/api/plugins`。普通插件、独立 Skills、模型供应商入口不变。
- `apps` 的每项包含 `id/version/name/description/publisher/category/platforms/connection/fields`；可选 `icon/homepage/notice/skill_ids/plugin_source`。
- `connection` 声明固定 HTTPS MCP 地址及 `auth: none | fields | oauth`。OAuth 为授权码 + S256 PKCE 公共客户端；可声明 `client_id/scopes`，未提供 client_id 时要求服务支持动态注册。
- `fields` 支持 text/password/select/boolean/number，默认值、必填、帮助、选项及 `visible_when:{field,equals}`。`header/prefix` 表示受控请求头绑定；`secret:true` 的值不保存到普通配置。目录不接收可执行脚本或任意启动命令。本机应用使用下述固定包声明。
- 新的协议或认证机制需要客户端适配；不能把未知方式标成已支持。
- 客户端先显示本地通过校验的目录；应用与插件目录分别按五分钟有效期在打开时后台更新，手动刷新立即更新两者。外部应用目录刷新失败明确显示缓存时间和错误；缓存本身也损坏时同时给出两处原因。服务器下线不影响内置工具及已有连接的管理。
- 目录逐条校验：标识为空、重复或占用 `builtin:` 仍整份拒绝；单个条目使用本客户端不认识的认证方式、字段类型或结构时只跳过该条并在目录页列出“需要更新 AIPP”，其余应用照常可用。

## 应用配套技能

安装应用时，客户端按连接快照中的 `skill_ids` 从官方技能目录解析全部明确列出的目录。调用 `install_app_skills` 只传连接 ID，不传凭据或下载地址。安装器复用同源技能或内容一致的手动安装，保留同名冲突目录并报告原因。安装后重新扫描并核对所有目标。仅查看详情时通过 `list_skills` 检查目标目录，不下载技能。缺少技能或上次安装失败时可单独补装，不重复创建连接。

原生应用的 `plugin_source` 通过能力包安装器处理，已有安装回执时不自动升级。独立能力包、托管 CLI 沿用各自的安装机制。安装配套技能不变更助手绑定。断开或删除连接保留共享技能，能力包卸载按包管理文件。

## 客户端状态与身份

### GitHub Agent 插件包

`mcp/apps/bundles` 独立处理公开 GitHub marketplace 与 Agent 插件包，不执行清单中的 JavaScript。安装以仓库、目录的稳定摘要为身份，以固定 commit 和包文件摘要验证预览结果；应用数据目录下 `agent-plugins/<key>/current` 保存完整包及安装记录，`previous` 保存回退版本。Skills 使用 `agent_plugin:<key>/<skill-directory>` 稳定标识。

公开 HTTPS MCP 可派生 `agent-plugin:<key>:<server-name>` 应用定义，保存在 `agent_plugin_connection_definition`；实际连接仍以 `mcp_server.id` 为身份。复用旧连接不改变其应用归属。插件卸载只断开自身创建的连接。助手授权同时设置连接与安装包技能，但不取代逐工具权限。新增技能不会自动取得现有助手授权。

`connection.oauth_resource` 可声明与 MCP endpoint 同源但不同路径的 OAuth resource。发现元数据、授权及刷新按该 resource 执行，凭据绑定仍校验实际 MCP endpoint。Notion 公开清单声明根地址 resource，与 `/mcp` 传输地址不同；不能混用两者的 protected-resource 元数据。

完整包保存不等于全部宿主扩展均可执行。平台私有连接器 ID 会明确报告缺少公开接入。stdio 使用结构化连接绑定、插件 cwd 与加密环境变量，在发现/调用两端检查版本和凭据归属；执行期间阻止安装替换。命令进入技能索引，助手定义可按指定模板创建。自有 OAuth 支持 Secret POST/Basic 和固定 loopback 回调，Secret 仅存在于加密凭据中；清单中的私密客户端配置不会自动复用。产品入口、兼容矩阵和真实账号验收见 [GitHub 插件包](./product/21-GitHub插件包.md)。

`mcp_server.id` 仍是连接实例身份。`app_connection` 只记录应用关联、描述快照、配置名称、非秘密字段、凭据引用和状态，不复制工具。相同服务可创建多个独立连接；创建请求 UUID 幂等，不按地址或名称合并。高级自定义 MCP 保留原数据。

状态区分 connecting/available/unchecked/auth_required/disconnected/error；重启后先显示上次可用状态，启动时在后台复查已启用的可用连接，仅在结果变化时更新界面。开关启用与服务可用是两个维度。OAuth 只在明确连接操作中启动，正常工具调用不自动弹出授权或换账号。

等待登录时可重新打开同一次授权页面；重复创建请求返回原连接。新建连接在 OAuth 发现或凭据保存阶段失败时删除本次插入的连接行与凭据（被其他请求接管的实例不删），不留下无法使用的“需要重新登录”条目；重新配置已有连接失败则保留原实例。回调监听并发读取每个连接，浏览器预连接、空闲连接和 /favicon.ico 之类的请求返回 404 后继续等待，只有注册的回调路径决定结果。晚到的授权、检测和失败结果不能覆盖已经重新配置的连接。未检测工具数量显示未知，不能以 0 冒充检测结果。详情显示声明的 OAuth scopes 和配套技能状态。创建连接后，表单自动安装配套技能。浏览器授权与技能安装分别显示结果。

内置工具由本地 `builtin_templates()` 初始化，可在「我的应用」中管理。远端不能占用 `builtin:` 命名空间。实际工具定义、平台限制、禁删和管家专用范围以本地能力为准。

## 凭据与执行

目录连接的凭据使用本地加密 Vault，系统安全存储仅保管加密密钥，MCP headers 仅保存不可直接解出的引用；引用绑定 server ID 与精确服务地址。凭据在 Rust HTTP 传输创建时注入，普通模型和原生 Agent bridge 继续走原有执行链。请求头脱敏覆盖秘密字段绑定的请求头和 Authorization；非秘密请求头（如只读开关的 `true`）照常发送但不脱敏，避免把工具 schema 和结果里的常见值替换掉。连接描述无法读取时退回全部脱敏。重定向不携带认证继续请求，回调校验 state、路径、授权码唯一性，刷新序列化。响应和错误对已知认证字符串及其普通 JSON 转义形式脱敏，这不代表任意编码数据或同用户恶意进程的强隔离。

共同执行入口按会话核验权限。普通聊天校验助手对连接和工具的授权，桌面管家会话及管家创建的定时任务使用全局启用的连接和工具。两者都在实际调用前复核连接状态、配置版本和全局工具开关。持久化工具请求绑定连接配置版本，重新登录后原排队请求和批准失效，需重新发起。凭据刷新被取消时，后台存储写入仍与断开串行，避免清理后又写回。认证失败分两处判定，查询参数凭据按上节处理，其余连接在以下两处判定是否需要重新登录：凭据阶段（读取 Vault、令牌刷新）的错误由 AIPP 自己生成，可按 invalid_grant/invalid_client/令牌端点 HTTP 401/登录已过期/凭据不存在 判定；MCP 传输阶段由包装的 HTTP 客户端在服务返回 401（含 WWW-Authenticate 的 AuthRequired 或带状态的请求错误）时置位类型化信号，错误信息前加“服务返回 HTTP 401，拒绝了当前凭据”。工具调用返回的远端文本即使包含 401、invalid_client 也不参与判定。普通请求头和 OAuth 连接未带 WWW-Authenticate 的 401 目前仍无法从 rmcp 拿到状态码，按普通失败处理。令牌刷新在独立任务中完成并持有凭据锁，调用方超时或取消不会丢弃服务商已轮换的新 refresh token；同步模式的刷新协调同样不随调用方取消中断。OAuth 发现、刷新与撤销使用连接自身的代理设置（新建连接默认不走代理，与连接创建时的默认值一致）。

连接配置可单独调整 MCP 超时和全局代理开关，不必重新授权；HTTP 测试、发现及调用使用相同代理配置。启用代理但全局代理为空或无效时明确报错。

Windows Credential Manager / macOS Keychain / Linux Secret Service 使用 keyring 的原生后端。Android 尚未接入这套连接凭据存储，目录中的认证应用明确禁用新建；现有远程自定义 MCP 与内置工具继续按既有平台规则管理。Linux/macOS 后端尚需各自实机验收。

断开先停用连接、取消等待中的授权。若 OAuth 元数据声明 revocation_endpoint，依次撤销刷新令牌和访问令牌，再删除 Vault 凭据；撤销失败保留凭据供重试并显示具体失败，用户可明确选择删除凭据但不撤销服务商授权。未提供撤销端点或 PAT 连接只清理 AIPP 保存的凭据，提示去服务商账户设置撤销。断开不回滚已执行操作。凭据通过现有同步服务进行端到端加密同步；个人凭据保险箱（#298/#299/#301，见 [凭据保险箱](./product/22-凭据保险箱.md)）共用同一把 Vault 密钥、换钥与同步，但条目独立保存在 `vault_item`，不与连接凭据互相迁移；自定义 MCP 请求头/环境变量与 Provider API Key 可以引用保险箱凭据（`vault/config_ref.rs`，只发往用户保存时确认的目标）；目录应用连接仍使用自己的 `x-aipp-credential-ref`，两者不互相迁移。普通分享与任意 shell 凭据隔离（#300）仍属于后续需求。

## 首批描述

- Notion：官方 HTTP MCP，浏览器 OAuth；无客户端注册信息时动态注册。
- GitHub：官方 HTTP MCP，用户主动提供 PAT 的独立接入方式。未配置 AIPP 的 OAuth 应用，因此不展示浏览器登录，也不把 PAT 当 OAuth 失败后的自动降级。

服务端发布前客户端可能收到旧 SPA HTML 或接口错误，会显示目录加载失败，不能显示虚假的外部应用或连接成功。服务端目录与客户端可以分别发布；helper 发布须验证既有 Skills/Plugins 接口，不能夹带工作区未提交的无关改动。

## 验收

1. 打开设置 → 能力：「发现」显示外部应用和能力包，「已安装」中可查看内置工具和已有 MCP（移动端仍是「应用与工具」的应用目录和我的应用）。能力页的 `/api/v2` 目录接口见 [能力页](./product/24-能力页.md)。
2. 通过详情管理旧内置工具，检验原工具/提示词开关及禁删保护；旧 HTTP/stdio 编辑和 JSON 导入仍可达。
3. 发布 `/api/apps` 后出现外部应用；断网刷新显示缓存及错误，现有连接可管理。
4. 用测试账号执行 Notion OAuth 和 GitHub PAT；验证拒绝、过期、重启、重新登录、断开以及两个不同连接，不能用模拟测试替代。
5. 从助手授权页检查原绑定；停用的连接也显示保存的授权，不因全局停用伪装成未授权。
6. 普通模型和原生 Agent 分别读取/调用所选工具；没有助手授权时不发现工具，原执行审核继续生效。

## Vault 与加密同步

- `system.db/credential_vault` 保存密文，`credential_vault_key` 只记录系统安全存储槽位和公开派生参数。未配置同步口令时采用随机密钥；设置后与 provider secret 共用派生密钥。密钥只在 OS store，不在 Vault 数据库或同步服务器保存明文。
- 空 Vault 的状态查询不创建随机密钥。系统安全存储不可用时暂停凭据同步，保留已有密文与待同步事件，普通数据仍可同步；旧凭据迁移失败时暂停秘密扫描，待解锁后重试，不回退到明文。未就绪的凭据事件在批次大小限制前排除，避免堵塞普通数据。
- 换钥先准备并验证新 OS 槽位，再用事务重加密全部本地 Vault 行并切换密钥指针；未参与同步的旧随机密钥在提交后清理；旧同步密钥保留到已观察的远端凭据全部完成重加密后清理，失败保留清理任务。旧 provider 缓存与旧逐条 keyring 凭据可迁移。保护同步服务登录 Token 的旧 master key 不在本次删除范围。
- `mcp.app_connection` 同步非秘密配置与连接引用；`mcp.vault_secret` 同步加密凭据。未设置同步口令时只有前者同步，其他设备会收到连接但没有凭据：`list_app_connections` 按本机 Vault 是否有该引用返回 `credential_on_device`（每台设备各自计算，不同步）与 `credential_sync`（not_configured/needs_passphrase/mismatch/ready/unavailable）。“此设备没有凭据”不算认证失败，不停用连接、不写会同步的状态；验证在该设备直接报错而不写“连接失败”，执行报具体原因。界面在该设备显示原因与口令设置入口（需要输入或更新口令时提醒，未设置口令时只做灰色提示），不提供重新登录；从菜单重新配置会提示新凭据将替换其他设备正在使用的凭据，断开会提示无法撤销服务商授权。服务归属使用 `mcp.server` 同步身份，接收端重绑定本地编号；本地密文与传输密文分别绑定各自身份。
- 未解锁/密钥不匹配的密文进入 pending，不覆盖本地值。删除使用现有版本化 outbox/tombstone；换钥后清理可确定未生效的旧版本 outbox，有未知上传结果或未解密远端凭据时拒绝换钥。
- 同步模式下 OAuth 刷新先同步最新凭据，再通过 `/v1/sync/vault/claim-refresh` 申请当前版本刷新权；完成后上传新密文。服务端只存身份、版本与请求标识；不能确认的刷新不自动重试。Sync Server 在 status 返回 vault_protocol=1，拒绝旧密钥版本覆盖新版本，并协调刷新；旧服务端缺少协议时明确要求升级。
- 目前 provider 本地配置表的存储格式不变；本次统一的是实际同步密钥与应用 Vault，不宣称已将所有历史自定义 MCP 或 provider 本地字段迁入 Vault。

## Helper 插件目录与分发

- `/api/apps` 的 `plugin_source:{repo,git_ref,path}` 关联已发布插件；旧连接快照可使用当前目录的同应用关联。
- `GET /api/agent-plugins/catalog?repo=...&ref=...` 返回 `{revision,entries:[{name,description,category,source}]}`；客户端将其与应用目录合并、按来源去重。
- `GET /api/agent-plugins/preview?repo=...&ref=...&path=...` 返回预解析 `Preview`（技能、说明、图标、连接器、版本、摘要、文件清单）。helper 从随发布的静态资源读取，不在详情请求时访问 GitHub。
- `GET /api/agent-plugins/archive?...&revision=<sha>` 仅允许已发布来源和固定版本，服务端从已发布静态资源分块流式返回归档。客户端禁止跟随重定向，仍本地解包、检查路径与摘要，不信任声明替代安装校验。
- 此次发布集合为固定提交的 62 个包。helper 未发布的来源返回 404，旧预览版本返回 409；不自动回退直连 GitHub。已安装记录仍可离线管理。
- 新客户端依赖 helper 同步发布这些路由与静态资源；线上未更新时显示明确加载错误，不能宣称上线完成。

### 目录首页、分类分页和应用详情

- `GET /api/apps?lang=zh-CN` 返回版本和分类。每类含稳定标识、名称、总数及最多 6 张卡片。默认中文；支持英文。首页支持 ETag 和 304，客户端先显示本地缓存，5 分钟后后台验证。
- `GET /api/apps/page?category=development&cursor=0&version=…` 每页最多 18 张卡片。使用返回的 `next_cursor` 继续；为空表示结束。可传 `q` 跨全目录搜索，或传 `scope=native` 只浏览可连接应用。版本变化返回 409，客户端刷新后从第一页加载。
- `GET /api/apps/:id?lang=zh-CN` 返回单个应用的连接定义和 `tool_summaries`。摘要按应用和语言存为静态资源，首页及分页无需读取。工具权限和实际能力仍由连接返回。旧桌面客户端请求裸路径时保留有界的兼容清单。

## 声明式 HTTP 连接

目录详情可声明 `connection.transport = "http_api"`、`auth = "fields"` 及 `connection.http_api`。协议版本 1 包含可选的 HTTPS 密钥创建链接 `key_url`、无参数 GET 工具名 `probe` 和 `tools`。每项声明 name、description、input_schema、method 和 path。路径模板只接受完整片段参数；query 绑定标量查询参数，headers 绑定经过编码的自定义元数据头；body 可为 json 或 base64，后者发送原始二进制。可用 result_pointer 提取 JSON 字段。

安装将校验后的定义存入 app_connection.definition，凭据按连接 ID 和固定 HTTPS 目标绑定。验证时执行 probe 并将快照中的工具交给现有 MCP 目录。调用使用同一助手授权、工具审核、取消、代理、凭据注入与结果遮盖机制。HTTP 请求禁止跟随重定向或自动重试。重新获取在线目录不改变已安装定义；详情菜单的“更新接口定义”要求在表单确认当前服务地址、重新填写凭据，并以事务替换快照。

## CLI 应用

支持此协议的客户端在分类与分页请求中传入 `managed_cli=1`。详情使用 `connection.transport = managed_cli`，`connection.managed_cli` 声明固定版本、原生系统和架构对应的归档、归档和可执行文件各自的 SHA-256、包内程序及 Skills 路径、授权步骤、账号检测和已注册工具的参数数组。Windows 程序使用 ZIP，macOS 和 Linux 程序使用 tar.gz。抖音将 Skills 随程序分发，飞书另取同版本的 Skills 源码 ZIP。两项均从上游官方地址下载。目录中的命令只作为已校验程序的参数执行。

客户端按本机原生架构选包，安装、缓存和复用分别核对 Windows PE、macOS Mach-O 或 Linux ELF 的架构及程序摘要。Unix 托管程序具有当前用户执行权限，账号目录只允许当前用户访问。兼容文件可复用终端账号；隔离安装使用连接专属配置目录。飞书提供本地工具 `list_skill_guides` 和 `cli_help`，抖音账号连接只提供 `cli_help`。两项应用的 `cli_help` 都直接执行对应 CLI 的 `--help`，具体业务命令由 CLI 和配套 Skills 提供。已有连接在「重新配置」后使用新清单。

支持文本输出的客户端在详情请求中传入 `cli_text=1`。工具声明 `output: "text"` 时，客户端在命令成功退出后原样返回标准输出的 UTF-8 文本，保留缩进和结尾换行。省略该字段时沿用 JSON 结果与错误处理。helper 仅向客户端提供其支持的工具，缺少可用工具时返回 HTTP 426。

飞书与抖音均支持 Windows、macOS 和 Linux 的 x64、ARM64 安装，飞书还提供 Linux RISC-V 64。抖音 Linux ARM64 可安装程序和 Skills；上游设备 SDK 无法发起扫码和续期。该目标通过清单中的 `login_unavailable` 说明限制，客户端保留复用有效账号的入口。抖音 macOS 和 Linux 的 `update_endpoints` 将 AIPP 启动的 CLI 版本检查和升级下载限定在 helper 的当前审核版本路径；终端独立启动时沿用其原有更新配置。

抖音 CLI 1.0.5 在默认 Windows 登录环境使用 DPAPI。隔离安装按连接设置上游支持的 `DOUYIN_OPEN_CLI_AUTH_DIR`，CLI 在该目录以明文保存令牌和私钥。应用目录的说明展示这项区别。这些文件保存在当前设备，AIPP 仅保存绑定的账号标识。断开连接停用 AIPP 工具，保留本机 CLI 的登录状态。

安装完成后即可扫描并读取配套 Skills。helper 可以在工具上声明 `local: true`，用于可在独立配置下免账号执行的命令。新连接优先启用这些本地工具，保存 `mode=local`；验证时执行清单中的第一个本地工具，运行时只分发这个分组内的命令。账号连接由用户单独发起登录。helper 在 `login` 中声明初始化、开始和完成授权的参数，以及从返回值读取二维码文件、浏览器链接、临时设备码、等待状态和重试间隔的 JSON Pointer。用户点击“已授权，检查账号”后，客户端按清单检查原授权。临时设备码仅在进程内传给同一连接的完成命令。读取账号时按 `identity` 声明的稳定标识核对身份。确认页显示账号名称；身份结果缺少名称时，按可选的 `identity.profile` 声明读取当前账号昵称，再核对标识。资料读取失败时可以原地重试。用户确认后运行 `probe_tool` 指定的只读工具，成功后连接才可用。读取配套 Skill 时附上经过摘要和架构校验的本机 CLI 路径；访问连接账号时通过本轮获准的工具执行。

应用首次注册或经用户刷新新增的工具默认启用，自动运行默认关闭。刷新保留已有工具的启用与自动运行设置。CLI 工具通过清单中的 `parameters` 声明必填字符串、固定长选项和可选的数字 ID 约束，客户端按独立参数传值。已有账号可在「重新配置」中确认同一账号，使用同版本、同摘要程序的新工具清单并保留本机登录。

## 远程 MCP 扩展授权

桌面能力页和应用目录请求用 `mcp_oauth_ext=1` 表明支持以下方式。缺少该标记时，Helper 隐藏依赖这些能力的应用和对应的 AIPP 发现页指南。

- Make 与 Adobe for Developers 使用 `dcr_client_secret_post`。动态注册请求使用 `client_secret_post`，注册结果必须包含客户端密钥。授权码交换、刷新和撤销复用机密客户端流程。其他动态注册默认使用公共客户端。
- HubSpot 使用用户提供的 `oauth_client_id` 和 `oauth_client_secret`，回调为 `http://127.0.0.1:42761/oauth/callback`。公开 ID 和凭据分开处理。用户需先在服务商侧登记该回调。
- 桌面端同时声明 `mcp_instance=1&mcp_ragflow=1` 时可连接 RAGFlow。必填的 `ragflow_url` 使用公共 HTTPS 域名，地址路径须以 `/api/v1/mcp` 结尾。客户端先绑定用户填写的完整地址，再保存独立的 Bearer API Key。地址和凭据均不提交给 Helper。
- Metabase 使用 `metabase_url`，由客户端把目录占位地址换为用户实例的 HTTPS 地址。只接受 `/api/metabase-mcp` 服务路径，发起授权前绑定实际目标。实例地址无需提交给 Helper。

应用与技能的关联提供操作指南。安装指南不会下载第三方程序，也不会替用户连接账号或授予工具权限。
