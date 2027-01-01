# AIPP Sync Server

托管会员、加密空间、内部邀请与自建升级见 [会员服务部署和运维](MEMBERS.md)。默认启动方式仍为自建。

### 加密空间的压缩、分块和分页

先将数据库迁移到 `0011_upload_parts` 并升级服务端。新客户端通过 `/v1/sync/status` 的 `transfer_version=1` 识别支持能力，未声明时沿用原传输流程。建议在同一空间的所有设备都升级后再开始写入。旧密文直接可读，不做全库改写。旧客户端拉到压缩记录时会收到 409，需升级后再拉取。

- 每个对象独立压缩。至少 1 KiB 且压缩后可节约 64 字节以上才使用 zlib，专用凭据记录跳过。客户端把格式标记、原始长度和压缩内容一同加密，服务端保留 `sealed.v1` 外层和 `fields.codec=zlib1`。配额按实际密文字节数核算。先认证解密，再按声明长度解压，解压上限 256 MiB。
- 上传大对象先用 `GET /v1/sync/chunks/upload/{sha256}?total=字节数` 查询进度，再对同一路径附加 `offset` 用 PUT 发送密文原始字节。每块 4 MiB，最后一块可更小。请求携带原授权、设备和空间代次，服务端按账号、空间代次、设备和密文摘要隔离。单条密文上限 128 MiB，未提交分块合计每账号上限 256 MiB，最后上传后 24 小时过期。最终通过常规 push 的单条事件引用摘要，校验完才进入原有版本冲突、幂等与配额检查。未提交的分块不会出现在拉取结果中。
- 拉取时附加 `max_bytes=4194304`。按实际 JSON 大小和条数中先到的上限分页。超出单页的密文单独返回下载描述，使用 `GET /v1/sync/chunks/download/{seq}?offset=字节位置` 下载。客户端校验每块及完整密文摘要，本机只暂存密文，解密并完成原有入库流程后再推进游标。
- 换钥与旧空间迁移仍使用原有暂存验证接口及其单对象大小限制。使用 [双设备同步基线](SYNC_BASELINE.md) 做中断及公网对照。

## 依赖版本

Docker 构建和本地安装共用 `requirements.txt` 中的运行时版本约束。更新依赖时在本目录运行 `uv pip compile pyproject.toml --python-version 3.12 --universal --upgrade --output-file requirements.txt`，重新安装并运行测试。仅供测试使用的 HTTP 客户端和证书包在 `dev` 中声明。已部署服务需重新构建镜像并替换容器才会生效。

## 简介

AIPP Sync Server 是面向 AIPP 桌面端数据的**业务级同步服务**（FastAPI MVP）。

它**不会**直接同步 SQLite 数据库文件。客户端通过 HTTP API 推拉业务事件：

| 能力 | 路径 |
|------|------|
| 推送本地变更 | `POST /v1/sync/push` |
| 拉取远端变更 | `GET /v1/sync/pull` |
| 实时通知（SSE） | `GET /v1/sync/notify` |
| 登记或释放主动整理执行设备 | `PUT /v1/sync/proactive/owner`、`DELETE /v1/sync/proactive/owner` |

服务端保存同步对象快照、变更日志、设备与基于 Token 的账号隔离。

模型设置的供应商全局 ID 保存在 `payload.refs.value_provider_id`。组合设置的 `fields.value` 为 `模型代码%%@ref`，独立供应商设置为 `@ref`。客户端在推拉请求中发送 `X-AIPP-Provider-Refs: 1`，并在写入本机配置前解析引用。部署迁移 `0006_provider_settings` 前先升级客户端，旧客户端遇到新格式会收到升级提示。迁移保留原始事件，并为有可靠来源映射的旧设置追加新版本。

---

## 核心概念

### Account（账号 / 同步空间）

Account 是服务端的同步空间，**不是**当前桌面端的登录账号。

本 MVP 里：所有绑定到同一 `sync_account.id` 的 Token，读写同一份远端变更日志与对象快照。

本地开发常用：

```text
account_id: default
token:      dev-token
```

启动时，仅当设置了 `AIPP_SYNC_BOOTSTRAP_TOKEN` 才会自动创建 bootstrap 账号与 Token（**代码中无默认 token**）。  
若 `AIPP_SYNC_BASE_URL` 指向**非 localhost**，服务会拒绝空 token，以及公开文档里的 `dev-token`。

### Token（令牌）

客户端认证方式：

```http
Authorization: Bearer <token>
```

服务端在表 `sync_token` 中只存 token 的哈希，不存明文。

本地开发请显式设置，例如：

```bash
export AIPP_SYNC_BOOTSTRAP_TOKEN=dev-token
```

正式部署请生成私有 token：

```bash
openssl rand -hex 32
```

Token 默认有效期由 `AIPP_SYNC_TOKEN_TTL_DAYS` 控制（默认 365 天；`0` 表示永不过期）。可用 `/v1/admin/*` 管理。

### Device（设备）

Device 表示一台 AIPP 客户端安装。

- Push 请求在 JSON 里带 `device_id`
- Pull / Notify 请求在请求头带 `X-AIPP-Device-ID`

首次看到「合法 Token + device_id」时，服务端会在该 Token 所属空间注册设备，登记主键为 `(account_id, id)`。同一安装可以保留 `device_id`，在同一服务器的多个空间各有一条独立记录；名称、活跃时间和吊销状态互不影响。在 X 空间吊销设备只阻止它访问 X，不影响 Y，也不会因切换回来而解除 X 的吊销。

不同空间的变更、对象、设备列表和通知仍按 Token 隔离。客户端切换到不同历史的空间时应选择「新同步服务器」来重建游标基线；该流程保留并合并本地业务数据，不提供按空间隔离的本地资料库。

> MVP 限制：`device_id` 由客户端自报。后续版本会改为服务端签发的设备凭证。

---

## 最快上手（傻瓜一键）

前提：本机已安装 [Docker](https://docs.docker.com/get-docker/) 与 Docker Compose。

```bash
cd sync-server
docker compose up -d --build
curl http://127.0.0.1:8080/health
```

期望输出：

```json
{"status":"ok"}
```

然后在客户端填写：

- 同步服务地址：`http://127.0.0.1:8080`（或你的局域网 IP，如 `http://192.168.x.x:8080`）
- Bearer Token：`dev-token`

Compose 默认环境变量：

- `AIPP_SYNC_BASE_URL=http://127.0.0.1:8080`（视为本机，允许 `dev-token`）
- `AIPP_SYNC_BOOTSTRAP_TOKEN=dev-token`

> 生产环境请换成私有 token，并把 `AIPP_SYNC_BASE_URL` 改成非 localhost 的地址（非本机时拒绝空 token 与公开的 `dev-token`）。

数据持久化在命名卷 `aipp-sync-data` → 容器内 `/app/data`。停止服务：

```bash
docker compose down
```

如果桌面端保存主动整理设置时提示设备接口返回 404，请核对所连接服务的 `/openapi.json` 是否列出了上表中的设备登记接口。使用本仓库 Compose 部署时，在服务主机更新 `sync-server` 源码，沿用原 Compose 项目、配置和数据卷，运行 `docker compose up -d --build`。容器启动时会自动执行数据库迁移。接口可用后，在桌面端重新保存主动整理设置。

---

## 本地开发（uv + Python 3.12）

### Windows（PowerShell）

```powershell
cd sync-server
uv venv --python 3.12
.\.venv\Scripts\Activate.ps1
uv pip install -c requirements.txt -e ".[dev]"

$env:AIPP_SYNC_BOOTSTRAP_TOKEN = "dev-token"
alembic upgrade head
uvicorn app.main:app --host 127.0.0.1 --port 8080
```

若提示缺少 Python 3.12：

```powershell
uv python install 3.12
uv venv --python 3.12
```

### bash / macOS

```bash
cd sync-server
uv venv --python 3.12
source .venv/bin/activate
uv pip install -c requirements.txt -e ".[dev]"

export AIPP_SYNC_BOOTSTRAP_TOKEN=dev-token
alembic upgrade head
uvicorn app.main:app --host 127.0.0.1 --port 8080
```

本地默认：

```text
服务地址:  http://127.0.0.1:8080
数据库:    ./data/aipp-sync.db
账号:      default
Token:     需自行设置 AIPP_SYNC_BOOTSTRAP_TOKEN（本地常用 dev-token）
```

---

## Docker 单容器

不使用 Compose 时，可直接 build / run：

```bash
cd sync-server
docker build -t aipp-sync-server .
docker run -d --name aipp-sync \
  -p 8080:8080 \
  -v aipp-sync-data:/app/data \
  -e AIPP_SYNC_BASE_URL=https://sync.example.com \
  -e AIPP_SYNC_BOOTSTRAP_TOKEN=$(openssl rand -hex 32) \
  aipp-sync-server
```

说明：

- 容器以非 root 用户 `aipp` 运行；启动时先执行 `alembic upgrade head`，再启动 uvicorn（见 `Dockerfile` `CMD`）
- SQLite 默认路径相对工作目录 `/app`，即 `/app/data/aipp-sync.db`；**务必挂卷**到 `/app/data`，否则重建容器会丢数据
- `AIPP_SYNC_BASE_URL` 非 localhost 时，必须设置私有的 `AIPP_SYNC_BOOTSTRAP_TOKEN`
- 本版本仅支持并测试过 SQLite 后端

### 升级已有服务

升级前停止旧进程写入并备份数据库。Docker 启动时会自动运行迁移；本地部署请在与服务相同的环境变量、工作目录下先运行 `alembic upgrade head`，成功后再启动 uvicorn。只启动 uvicorn 的 `create_all` 不会更改旧表主键。

迁移 `0004_sync_device_account_key` 将旧的设备单列主键改为 `(account_id, id)`，保留已有设备 ID、所属空间、名称、创建/活跃时间及吊销状态，不改动 Token、对象或变更记录。若旧库由直接启动 uvicorn 创建、尚无 Alembic 版本记录，应先核对其实际结构并登记对应的历史基线，再运行升级；不要对未知结构直接 `stamp head` 来跳过迁移。

HTTP 请求/响应及客户端 schema 版本要求不变，旧客户端可继续访问升级后的服务端。**未升级的旧服务端仍不支持同设备跨空间登记**，客户端更新或更换 Token 不能代替数据库迁移。

如果多个空间已登记了相同设备 ID，旧表结构无法无损表示这些记录，`alembic downgrade` 会明确拒绝而不删除数据。此时应继续使用升级后的服务，或停机恢复升级前的完整备份；恢复备份会失去备份之后的变更。

---

## 环境变量

环境变量前缀：`AIPP_SYNC_`（由 `app/config.py` 的 `Settings` 读取，也可写在 `.env`）。

| 环境变量 | 代码字段 | 默认值 | 说明 |
|----------|----------|--------|------|
| `AIPP_SYNC_DATABASE_URL` | `database_url` | `sqlite:///./data/aipp-sync.db` | SQLAlchemy 连接串；Docker 下相对 `/app` |
| `AIPP_SYNC_BASE_URL` | `base_url` | `http://localhost:8080` | 用于判断是否本机部署；本机 host：`localhost` / `127.0.0.1` / `::1` |
| `AIPP_SYNC_BOOTSTRAP_ACCOUNT_ID` | `bootstrap_account_id` | `default` | 启动时创建的 bootstrap 账号 id |
| `AIPP_SYNC_BOOTSTRAP_TOKEN` | `bootstrap_token` | （空 / `None`） | 有值才创建 bootstrap token；非本机禁止空值与 `dev-token` |
| `AIPP_SYNC_TOKEN_TTL_DAYS` | `token_ttl_days` | `365` | Token 有效期（天）；`0` = 永不过期 |
| `AIPP_SYNC_MAX_REQUEST_BODY_BYTES` | `max_request_body_bytes` | `67108864`（64MB） | 按 `Content-Length` 提前拒绝过大请求体；`0` = 不限制 |
| `AIPP_SYNC_MAX_PAYLOAD_BYTES` | `max_payload_bytes` | `0` | 单个对象 payload 上限；`0` = 应用层不限制 |
| `AIPP_SYNC_MAX_EVENTS_PER_PUSH` | `max_events_per_push` | `500` | 单次 push 最多事件数（1–5000） |
| `AIPP_SYNC_MIN_CLIENT_SCHEMA_VERSION` | `min_client_schema_version` | `1` | 接受的最小客户端 schema |
| `AIPP_SYNC_MAX_CLIENT_SCHEMA_VERSION` | `max_client_schema_version` | `2` | 接受的最大客户端 schema |
| `AIPP_SYNC_STALE_LWW_TYPES` | `stale_lww_types` | `[]`（空列表） | 过期写入按「后写覆盖」接受的对象类型列表；默认空 = 其余类型报冲突 |

注意：

- **反向代理 body 上限**：若前面有 nginx / Caddy / 其它反向代理，必须把代理的请求体限制调到 **≥ 64MB**，与默认 `AIPP_SYNC_MAX_REQUEST_BODY_BYTES=67108864` 对齐。否则大对话/附件 push 会在代理层先被拒绝（常见 HTTP 413），客户端分批也救不了。nginx 示例：

  ```nginx
  client_max_body_size 64m;
  ```

- ID 字段（`event_id` / `object_type` / `object_id` / `device_id`）允许字符 `[A-Za-z0-9._:+/=-]`，长度 1–128（含 `+/=` 以支持 `natural:<base64>` 形式的对象 id）。
- `base_version` 必须 ≥ 0。

---

## 冒烟测试

服务已启动时，另开一个终端。

### 健康检查

```bash
curl http://127.0.0.1:8080/health
# 期望: {"status":"ok"}
```

### 同步状态

```bash
curl -H "Authorization: Bearer dev-token" \
  http://127.0.0.1:8080/v1/sync/status
```

### 简单 Push（bash）

```bash
curl -X POST http://127.0.0.1:8080/v1/sync/push \
  -H "Authorization: Bearer dev-token" \
  -H "Content-Type: application/json" \
  -d '{
    "device_id": "device-a",
    "events": [
      {
        "event_id": "event-1",
        "object_type": "conversation",
        "object_id": "conv-1",
        "operation": "upsert",
        "base_version": 0,
        "local_version": 1,
        "payload": {
          "fields": {
            "name": "测试对话",
            "updated_time": "2026-05-18T10:00:00.000Z"
          },
          "refs": {}
        },
        "client_schema_version": 1,
        "object_schema_version": 1
      }
    ]
  }'
```

### 简单 Pull（另一台设备）

```bash
curl "http://127.0.0.1:8080/v1/sync/pull?cursor=0&limit=10" \
  -H "Authorization: Bearer dev-token" \
  -H "X-AIPP-Device-ID: device-b"
```

若返回里能看到 `event-1`，说明 push/pull 通路正常。

### Windows PowerShell 版 Push

```powershell
$body = @{
  device_id = "device-a"
  events = @(
    @{
      event_id = "event-1"
      object_type = "conversation"
      object_id = "conv-1"
      operation = "upsert"
      base_version = 0
      local_version = 1
      payload = @{
        fields = @{
          name = "测试对话"
          updated_time = "2026-05-18T10:00:00.000Z"
        }
        refs = @{}
      }
      client_schema_version = 1
      object_schema_version = 1
    }
  )
} | ConvertTo-Json -Depth 10

curl -X POST http://127.0.0.1:8080/v1/sync/push `
  -H "Authorization: Bearer dev-token" `
  -H "Content-Type: application/json" `
  -d $body
```

---

## 客户端怎么连

1. 自建服务地址填：`http://127.0.0.1:8080`（本机）或 `http://<局域网IP>:8080`（同网手机/另一台电脑）
2. Token 填：`Authorization: Bearer <token>` 里的明文（本地 Compose 默认可为 `dev-token`）
3. 每台客户端使用自己的 `device_id`（Push JSON / `X-AIPP-Device-ID`）

局域网访问时，确保防火墙放行 8080，且客户端与服务器在同一网段。

---

## API 摘要

### `GET /health`

健康检查，无需认证。返回 `{"status":"ok"}`。

### `GET /v1/sync/status`

需要 Bearer Token。返回账号同步状态、最新 cursor、schema 版本范围、远端是否为空等。

### `POST /v1/sync/push`

需要 Bearer Token。提交本地变更事件，写入：

- `sync_object`：对象最新快照
- `sync_change`：追加变更记录
- `sync_device`：设备注册/更新

按 `(account_id, event_id)` 幂等。

### `GET /v1/sync/pull?cursor=0&limit=500`

需要 Bearer Token 与 `X-AIPP-Device-ID`。按 `seq` 升序返回 cursor 之后的变更。  
返回的 `cursor` 为本次最后一条的 `seq`；客户端应在成功应用后再更新本地 cursor。

### `GET /v1/sync/notify?cursor=<last_pulled_cursor>`

SSE 实时通知（`text/event-stream`）。需要 Bearer Token 与 `X-AIPP-Device-ID`。

账号 cursor 前进时（其他设备 push 成功，或订阅者已落后）发送：

```text
event: sync
data: {"cursor":12,"device_id":"device-a"}
```

旧版订阅在收到一次变更后结束。桌面使用 `continuous=true&sync=true&webhooks=true` 订阅同一条长连接，按需关闭其中一个主题。`webhooks` 仅限有效会员设备，默认关闭。新连接先发送 `ready`（数据是心跳秒数），随后根据游标和本设备待领取队列补发提示。收到 `sync` 后拉取变化，同源推送跳过。收到 `webhook_ready` 后调用 `GET /v1/webhooks/next`，按事件编号领取并处理，直到队列为空。提示不含正文或密钥。

默认每 60 秒发送 SSE 注释心跳，无业务时不访问数据库。代理需禁用缓冲并将读取超时设为大于两次心跳，例如 180 秒。取消固定回收，凭据失效、过期和设备撤销时重新鉴权。单进程部署使用内存分发通知。具体参数见[会员部署](./MEMBERS.md#管家-webhook)。

### Admin：Token 与 Device

任意有效 Token 可管理本账号：

```text
GET  /v1/admin/tokens                      列出 token
POST /v1/admin/tokens        {name}        创建 token（明文只返回一次）
POST /v1/admin/tokens/{id}/revoke          吊销 token
POST /v1/admin/tokens/{id}/rotate          轮换：发新 token 并吊销旧的
GET  /v1/admin/devices                     列出设备
POST /v1/admin/devices/{id}/revoke         吊销设备
```

---

## 跑测试

```bash
cd sync-server
# 已有 venv 时：
.venv/bin/python -B -m pytest -p no:cacheprovider app/tests
# 或：
pytest -p no:cacheprovider app/tests
```

Windows：

```powershell
.\.venv\Scripts\python.exe -B -m pytest -p no:cacheprovider app\tests
```

若 pytest 无法写入默认临时目录，请在普通用户 shell 中运行，或设置可写的临时目录。

同步 API 测试使用内存 SQLite，覆盖鉴权、账号隔离、幂等、冲突、删除、分页及
10,000 条消息先于依赖对象到达的场景。设备回归在新建库和实际 Alembic 升级库上覆盖同一 ID 的 X→Y→X 推拉、独立登记/名称/吊销、设备列表与通知隔离；迁移测试验证存量记录保留和无损降级限制。数据库不写入本机或部署中的服务数据。

另外，从仓库根目录可运行 Rust 客户端与实际 FastAPI 路由之间的集成测试：

```powershell
cargo test --manifest-path src-tauri/Cargo.toml sync::
cargo test --manifest-path src-tauri/Cargo.toml test_sync_server_multidevice_roundtrip -- --ignored --nocapture
```

第二条需要先安装 `sync-server` 测试依赖，默认使用其 `.venv` 中的 Python，也可
通过 `AIPP_SYNC_TEST_PYTHON` 指定 Python 可执行文件。客户端和服务端数据库均在
内存中，测试不读取真实 token 或业务数据；它验证 1,200 条消息、三设备、重发、
分页、重放及元数据重置。桥接使用 TestClient，因此不覆盖真实网络和桌面窗口。

服务端保存有序事件日志，不猜测客户端对象关系，也不会凭空创建缺失助手或会话。
依赖排序和落地重试由客户端执行；有限回归测试不能证明所有网络/并发情形均正确。

---

## 重置本地数据

停止服务后删除 SQLite 文件：

```bash
# 本地 uv 开发
rm -f ./data/aipp-sync.db

# Docker Compose：删卷会清空数据
docker compose down -v
```

PowerShell：

```powershell
Remove-Item .\data\aipp-sync.db
```

下次启动（且设置了 `AIPP_SYNC_BOOTSTRAP_TOKEN`）会重新创建默认账号与 bootstrap token。

---

## 当前 MVP 已实现 / 未实现

### 已实现

- FastAPI 服务
- SQLAlchemy 模型（本版本仅 SQLite 为已测试/支持后端；模型侧可兼容 PostgreSQL 风格）
- Alembic 迁移（容器启动自动 `upgrade head`）
- Token 认证（过期、轮换、吊销）与 `/v1/admin/*`
- 账号隔离
- 设备注册与吊销检查
- Push 幂等
- 基于 cursor 的 Pull
- SSE 实时 notify
- 过期写入冲突上报；可通过 `AIPP_SYNC_STALE_LWW_TYPES` 对指定类型做 last-write-wins
- Docker / Compose 一键起服

### 未实现

- 面向终端用户的账号 / Token 管理 UI
- 密钥（secret）同步
- 大文件 / blob 同步
- 冲突解决 UI
- 生产级管理控制台
- 服务端签发的设备凭证（当前 `device_id` 为客户端自报）


## 客户端切换服务器检查（可选扩展）

新增 `POST /v1/sync/inspect`，使用现有 Bearer Token，接收 `{"sequences": [1, 2]}`（最多 10 个历史位置）。响应包含当前账号、最新游标、严格空库判断、指定位置的历史变更及 API Key 同步口令的公开校验配置（不含口令或密钥）。查询严格限定当前账号，不注册设备、不修改同步数据。

此扩展不新增表或执行历史摘要回填，不改变现有 `status/push/pull/notify` 的请求和响应行为，也不提高最低客户端版本。旧客户端可继续正常同步；新版客户端访问旧服务端时，自动检查显示“不支持”，用户仍可自行选择迁移或新服务器。

完整迁移应保留账号、对象、墓碑、变更历史和 Token；切换时避免新旧服务同时接受写入。抽样检查不是全量完整性验证，客户端仅在用户最终确认后保存新地址。此功能不会自动重建服务端数据。
## 应用凭据同步

新版客户端增加 `mcp.app_connection` 与 `mcp.vault_secret` 对象，秘密值只能以加密 envelope 上传。新密钥校验记录先发布，服务端拒绝不匹配当前密钥版本的凭据写入，防止离线设备覆盖新密文。服务器不持有加密密钥或 OAuth Token 明文。

`POST /v1/sync/vault/claim-refresh` 按账号、凭据对象、服务器版本协调 OAuth 刷新。同一版本只允许一个刷新请求；重试相同 claim ID 幂等。刷新中断后不会靠超时释放来盲目重用旧 refresh token，客户端需等待新凭据同步或重新授权。

升级部署需运行 `alembic upgrade head`（新增 `0004_vault_refresh_claim`）；新安装自动建表。status 新增 vault_protocol=1；应用 Vault 同步要求升级服务端，以保证换钥版本检查和跨设备刷新协调。该改动不涉及 aipp-helper 的应用目录服务。

两个已发布的 `0004` 修订通过 `0005_merge_device_vault` 汇合，不改写历史版本号。已有服务无论先升级了设备作用域还是 Vault 刷新协调，运行 `alembic upgrade head` 都会补齐另一项迁移，最后收敛为单一 head。
