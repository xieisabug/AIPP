# 会员同步服务部署与维护

会员实例和传统自建实例使用同一份 sync-server 源码，必须分开运行，分别使用独立数据卷。原服务的访问令牌不具有会员后台权限。会员入口由 sync-server 提供，不依赖 aipp-helper。

公开试用前，先按[双设备同步基线](./SYNC_BASELINE.md)核对正式域名的加密上传、新设备恢复和重复提交。

## 私有试用

从本目录运行以下命令。默认只监听服务器的回环地址，关闭公开注册。镜像启动时执行数据库迁移，运营配置在 compose.member.yaml 中。

```sh
docker compose -f compose.member.yaml up -d --build --wait
docker compose -f compose.member.yaml ps
curl --fail http://127.0.0.1:18080/health
```

在允许访问服务器的设备通过 SSH 转发端口，保持连接。将下方的主机替换为实际部署地址。转发只监听本机，不能把本机 HTTP 端口直接暴露到局域网或公网。

```sh
ssh -N -T -o ExitOnForwardFailure=yes -o ServerAliveInterval=30 -L 127.0.0.1:18080:127.0.0.1:18080 user@server
```

本机打开 [会员入口](http://127.0.0.1:18080/member)。如需用桌面端测试回环服务，在构建测试版时将 `VITE_AIPP_MEMBER_URL` 设为 `http://127.0.0.1:18080`。在「设置 → 数据与同步 → AIPP 会员」发起登录。每台设备分别使用自己的会话，独立资料夹中首次登录更适合试用。

## 发放账号和管理权益

会员实例的 `/` 与 `/member` 都显示账号页面。没有预设管理员密码或自动获得管理权限的首位注册用户。首次部署时，运维人员先用下方的 `invite` 命令为自己签发邀请，在网页选择「接受邀请」并设置个人密码。随后打开 `/member?admin=1`，用 `admin-code` 命令为同一账号生成短时管理码。后台管理授权与同步容量相互独立，需要时再为自己的账号开通会员。

具有服务器运维权限的人员可在部署目录执行下列操作。邀请码 24 小时内有效，单次使用。通过安全渠道提供给对应人员，禁止写进源码、部署配置或日志。注册人自行设置密码。后台授权还需已登录账号的密码和 5 分钟内有效的服务器管理码。管理会话绑定当前浏览器，15 分钟后失效。

```sh
docker compose -f compose.member.yaml exec member python -m app.member_admin invite person@example.org --reason trial
docker compose -f compose.member.yaml exec member python -m app.member_admin admin-code operator@example.org --reason maintenance
docker compose -f compose.member.yaml exec member python -m app.member_admin list
docker compose -f compose.member.yaml exec member python -m app.member_admin grant person@example.org --days 30 --reason trial
docker compose -f compose.member.yaml exec member python -m app.member_admin audit
```

在 [会员后台](http://127.0.0.1:18080/member?admin=1) 使用管理员账号登录并完成二次验证。变更必须填写原因。后台不提供明文查看、代解锁或代清空。

- 在「账号列表」输入部分邮箱或选择会员类型、冻结状态。点击账号旁的「管理」可以增加会员天数、设为永久会员、取消会员、冻结或解冻。增加天数时先预览到期时间，再提交。
- 在「邀请新用户」填入受邀邮箱和原因，生成后立即复制邀请码并自行转交。关闭弹窗后无法查看原码。「待接受邀请」只列出有效邀请，重新生成和撤销都会让原码失效。
- 在「操作记录」按目标邮箱查找变更，核对操作人、时间和原因。

## 监测异常增长与核对恢复副本

以下命令在有源码和 Docker 权限的部署主机上运行。脚本也可以从运维电脑通过 SSH 标准输入发送给容器。脚本仅输出汇总值，不列出账号、设备标识、令牌或数据内容。

```sh
docker compose -f compose.member.yaml exec -T member python - < scripts/check_member_storage.py
docker compose -f compose.member.yaml exec -T member python - --audit < scripts/check_member_storage.py
python scripts/check_member_storage.py /path/to/restored/members.db --audit
```

日常检查限制在最近一万条变更中统计过去一分钟的高频对象。单个对象至少 45 次变更或磁盘可用空间少于 10% 时退出码为 1。若 `busy_multi_device_objects` 持续大于零，先检查正在写入的设备版本及同步队列。停止异常设备上传并保留待上传项，核对聊天分叉的归属和正文。不要依据版本号直接删除历史。

在低峰或恢复副本上使用 `--audit`。它检查 SQLite、外键、加密对象类型、用量和每个对象的当前变更。异常退出码为 2。脚本执行错误也应告警。逻辑用量 `used_bytes` 与历史记录体积 `change_payload_bytes` 分开观察，`database_bytes` 仅统计主数据库文件，另留意 WAL 和备份文件。该检查不能代替客户端解密核验。

恢复演练使用 SQLite 在线备份接口取得一致副本，独立加密后转移到受控位置。不要从运行中的数据库单独复制主文件。先在无外网、没有发信配置的临时环境恢复。检查副本后，核对备份之后的清空、设备撤销和账号冻结记录。无法核实时不能让旧会话和旧空间直接恢复对外服务。使用合成测试账号在客户端导入测试密钥，核对历史会话、删除、离线编辑和重复上传。演练不得覆盖现有数据卷。

## 公开注册前

- 将域名接入可信 HTTPS 反向代理，转发到部署主机的回环端口。禁止直接暴露容器端口。为 SSE 关闭响应缓冲，允许长连接。限制请求大小、并发和邮件请求频率。仅信任指定的反向代理提供的真实客户端地址，避免所有用户共用一个限流标识。禁用请求正文、认证头和授权参数记录。
- 配置 `AIPP_SYNC_BASE_URL` 为准确的 HTTPS 源站，不带子路径。客户端构建时通过 `VITE_AIPP_MEMBER_URL` 指定同一源站，设置页不提供修改入口。校验浏览器登录回环、退出、设备移除与失效会话。
- 在 Resend [验证发件域名](https://resend.com/docs/dashboard/domains/introduction)。用服务器机密配置设置 `AIPP_SYNC_RESEND_KEY` 和 `AIPP_SYNC_MAIL_FROM`，运行时通过 [发送接口](https://resend.com/docs/api-reference/emails/send-email) 发送验证码。勿将密钥写入前端。先测试常用邮箱投递、退信、限流和密码重置，再设置 `AIPP_SYNC_PUBLIC_REGISTRATION=true` 并重新部署。关闭该开关后仍可发放定向邀请。
- `AIPP_SYNC_FREE_BYTES`、`AIPP_SYNC_MEMBER_BYTES`、`AIPP_SYNC_FREE_DEVICES` 分别设置普通容量、会员容量与普通设备上限。容量使用十进制字节。每 6 小时清理加密空间超过 30 天的非当前变更，也可用 `compact` 命令处理一批。不要直接清空同步日志或按消息日期删除对象。
- 上线前实施异机加密备份、恢复演练、空间隔离和权限复核。备份需单独保护邮箱和元数据。监控物理磁盘、同步积压、异常版本增长、邮件失败及接口错误。恢复时处理备份后的清空与撤销操作，防止旧会话恢复访问。数据库已有加密空间时禁止降级到不能识别加密边界的旧服务。

## 管家 Webhook

升级会员服务时先备份数据库并安装 pyproject.toml 的依赖，停止旧进程写入后运行 Alembic 到 `0014_webhook_queue` 或更高版本。迁移会给现有事件补入队序号，保留待领取的正文。公开接收地址为 `POST /hooks/{id}`，设备管理与领取走 `/v1/webhooks`。代理需保留原始请求正文和验证头，为 `/v1/sync/notify` 禁用缓冲，保持代理空闲超时大于两次心跳（默认心跳 60 秒，建议代理空闲超时 180 秒），禁止记录请求正文、查询参数、验证头和密钥。提供 Content-Length。仅使用共享令牌的自建实例不注册这些路由。

会员服务用 Fernet 加密待领取的事件和入口密钥。可在初次启用前配置 `AIPP_SYNC_WEBHOOK_KEY`，使用 `cryptography.fernet.Fernet.generate_key()` 生成并通过部署环境注入。未指定时，SQLite 部署在数据库旁自动创建 `members.db.webhook-key`。单独保护和备份此文件或部署密钥，恢复时保持一致。不要直接换成另一把密钥。只复制数据库不能恢复原 Webhook 的验证密钥和待处理正文。

Webhook 额度由会员服务统一判定。普通与会员参数的前缀分别为 `AIPP_SYNC_FREE_WEBHOOK_` 和 `AIPP_SYNC_MEMBER_WEBHOOK_`，后缀与默认值如下表。调整配置后重启服务生效。

| 后缀 | 普通用户 | 会员（含永久） |
| --- | ---: | ---: |
| HOOKS（入口） | 3 | 20 |
| MONTHLY（每月） | 1,000 | 20,000 |
| MINUTE（滚动 60 秒） | 15 | 60 |
| PENDING（待领取） | 30 | 200 |
| BYTES（查询参数和正文合计） | 262,144 | 1,048,576 |

仅新事件成功入队计一次。按会员身份汇总，月初以北京时间为准。删除入口和清空同步空间保留用量。用量表只记录会员、入口、事件编号、时间和提醒等级，维护任务清理超过 32 天的记录。升级时按仍保留的历史事件补记，已清理的历史无法追溯。请求超限返回 413，调用频率、月额度或积压超限返回 429。会员到期后在下次操作时按创建顺序保留最早启用的入口，超额的自动暂停并取消未领取事件。

领取后移除队列中的正文，超过 24 小时的未领取事件停止派发。维护任务每 6 小时清理过期正文与超过 7 天的状态记录。推送和自动同步共用设备 SSE，`AIPP_SYNC_NOTIFY_HEARTBEAT_SECONDS` 控制心跳间隔。通知分发依赖同进程内存，当前部署应使用单个 Uvicorn 工作进程。跨进程修改账号时不会触发进程内的主动断开，实际事件通知、领取和重连会重新校验权限。接入示例见[管家说明](../docs/product/18-Butler任务系统.md#外部接入与-webhook)。

## 自建升级

自建不开启 `AIPP_SYNC_MEMBERS`，仍然使用访问令牌。先备份原库，升级所有参与设备及服务器，核对所有设备已传完本机编辑。空账号可以直接初始化。旧空间必须由已同步且已解锁凭据的 AIPP 发起原地迁移。管理员在自建部署目录执行下面的命令，多账号实例在末尾加上要操作的账号 ID。

```sh
docker compose exec sync python -m app.member_admin transition-code
```

授权码仅限本空间、一次使用，15 分钟内有效。自建换钥使用相同命令，会员自行在账号中心验证密码后领取。用户在 AIPP 里生成、保存并确认新密钥，按[数据与同步说明](../docs/product/15-数据存储.md#自建空间迁移与更换空间密钥)开始操作。原访问令牌、一次性授权码、空间密钥三者用途不同。自建迁移时旧数据会从原服务器发往发起设备，使用可信内网、SSH 转发或 HTTPS。

迁移前预留本地数据库备份、服务端暂存表、索引和 SQLite 事务日志所需磁盘空间。迁移按每页最多 128 个对象、目标 4 MiB 读取。大对象单独传输，默认 64 MiB 请求限制为外层结构预留 64 KiB，明文还需预留 Base64 编码开销。处理期间仅当前空间暂停同步写入。原设备可以在租约内继续已核验的批次。连续 15 分钟无请求后租约失效，原空间恢复可写，重新开始需要新授权码。接到错误时先检查是否已经完成最终切换，勿直接降级或覆盖数据库。

服务端在一个事务中将全部已核验的对象替换为新密文，保留当前版本、序号和删除标记，移除旧中间变更。此操作不保证擦除旧磁盘块、WAL、主机快照和已有备份。旧密钥泄露时，单独撤销丢失设备的会话，并轮换可能已暴露的第三方凭据。

## Windows 异机备份和恢复

从本目录使用安装了 Python 3.13、cryptography 和 pywin32 的 Windows 电脑执行。先核对 SSH 主机指纹、免交互登录和远端 Docker 权限。脚本默认读取 `sync-server-sync-1` 的 `aipp-sync.db` 和 `aipp-member-member-1` 的 `members.db`，其他容器命名需先调整 `offsite.py` 中的 SERVICES。服务器在数据卷内生成临时一致快照，预检要求可用空间不少于主文件大小的两倍加 1 GiB。单个快照需小于 64 GiB，超限即停止。

```powershell
.\scripts\Install-Offsite.ps1 -SshHost user@server
.\scripts\Install-Offsite.ps1 -SshHost user@server -Schedule
$root = Join-Path $env:LOCALAPPDATA 'AIPP\SyncRecovery'
$archives = Join-Path $root 'archives'
python -E -B "$root\offsite.py" drill --folder $archives
Get-ScheduledTaskInfo -TaskName AIPP-Sync-Offsite
```

首次手工备份成功后只需注册一次任务。每天本机时间 03:15 运行，依赖当前 Windows 用户已登录、电脑可用且 SSH 网络可达。错过后安排补跑，失败间隔 30 分钟重试两次。检查任务结果和 `last-backup.log`，定期演练。快照经 SSH 传输，在备份机使用 AES-256-GCM 加密，完整读回校验后每个实例保留最近七份。备份机不要与源服务器共用存储。

独立备份密钥受当前 Windows 用户的 DPAPI 保护，位于 archives 下的 recovery.dpapi。请将它另行导出到受保护的离线介质，妥善保管，切勿随归档放在一起。下例需替换盘符、归档名和恢复目录。导出的文件含明文备份密钥，只能写入不存在的文件。它可以解开整份服务端备份，包括旧库明文和账号信息，不能代替用户的空间密钥。

```powershell
python -E -B "$root\offsite.py" export-key --folder $archives --destination "X:\aipp-recovery.key"
python -E -B "$root\offsite.py" restore --folder $archives --archive "$archives\legacy-时间戳.aippbak" --destination "$root\quarantine"
```

更换备份电脑后将归档和脚本放入私有目录，使用 `--recovery-file "X:\aipp-recovery.key"` 进行 drill 或 restore。恢复目录使用支持硬链接的私有本地文件系统，例如 NTFS。drill 只验证临时副本，restore 校验后输出独立的隔离库，拒绝覆盖同名数据库或日志。令牌和设备全部撤销、会话和未完成的迁移清空、会员账号停用。先断开公网入口和邮件，在新卷上恢复，使用新的自建令牌，核对备份后发生的清空、冻结、换钥、设备撤销与权益变化。核对无误后逐个恢复账号访问，使用测试账号验证客户端同步，最后再切换流量。勿将旧服务和恢复副本同时开放写入。

## Cloudflare Tunnel 和 Resend

在[已有隧道](https://developers.cloudflare.com/cloudflare-one/networks/connectors/cloudflare-tunnel/get-started/create-remote-tunnel/)添加 Published application，主机名例如 `sync.example.org`，服务地址为同一主机上的 `http://127.0.0.1:18080`。不要发布原自建 8080。会员与同步路径不缓存，避免在桌面同步 API 前添加交互式登录或挑战页面。核对 /health、浏览器登录、设备回调以及同步长连接。

在 [Resend Domains](https://resend.com/domains) 添加专用发信子域，按 [Cloudflare DNS 指引](https://resend.com/docs/guides/dns/cloudflare)完成验证。创建只允许该子域发信的 [Sending access 密钥](https://resend.com/docs/dashboard/api-keys/permissions)。本部署可以用以下脚本安全输入密钥，域名不带协议，发件人只填邮箱。

```powershell
.\scripts\Configure-MemberMail.ps1 -SshHost user@server -SyncDomain sync.example.org -FromAddress no-reply@mail.example.org
```

脚本仅在远端用户的 `~/aipp/member-sync/mail.pending.env` 暂存配置，权限 0600。核对域名、镜像和数据卷后，在对应部署的 `~/aipp/member-sync/current` 目录运行以下命令。仅适用于已有镜像配置的部署。将生效的环境文件纳入后续部署，避免重建时丢失配置。请勿打印环境文件或展开后的 Compose 配置。

```sh
docker compose --env-file .env --env-file ../mail.pending.env -f compose.member.yaml config --quiet
docker compose --env-file .env --env-file ../mail.pending.env -f compose.member.yaml up -d --no-build --wait
```

这一步仍关闭公开注册。确认桌面端构建使用同一 HTTPS 地址，在指定测试邮箱验证投递和密码重置，再按上面的公开注册检查清单操作。
