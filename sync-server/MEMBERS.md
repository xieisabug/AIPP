# 会员同步服务部署与维护

会员实例和传统自建实例使用同一份 sync-server 源码，必须分开运行，分别使用独立数据卷。原服务的访问令牌不具有会员后台权限。会员入口由 sync-server 提供，不依赖 aipp-helper。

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

本机打开 [会员入口](http://127.0.0.1:18080/member)。在 AIPP 的「设置 → 数据与同步 → AIPP 会员」确认地址，再发起登录。每台设备分别使用自己的会话，独立资料夹中首次登录更适合试用。

## 发放账号和管理权益

具有服务器运维权限的人员可在部署目录执行下列操作。邀请码 24 小时内有效，单次使用。通过安全渠道提供给对应人员，禁止写进源码、部署配置或日志。注册人自行设置密码。后台授权还需已登录账号的密码和 5 分钟内有效的服务器管理码。管理会话绑定当前浏览器，15 分钟后失效。

```sh
docker compose -f compose.member.yaml exec member python -m app.member_admin invite person@example.org --reason trial
docker compose -f compose.member.yaml exec member python -m app.member_admin admin-code operator@example.org --reason maintenance
docker compose -f compose.member.yaml exec member python -m app.member_admin list
docker compose -f compose.member.yaml exec member python -m app.member_admin grant person@example.org --days 30 --reason trial
docker compose -f compose.member.yaml exec member python -m app.member_admin audit
```

在 [会员后台](http://127.0.0.1:18080/member?admin=1) 使用管理员账号登录并完成二次验证。支持按邮箱查询、邀请、延长或取消会员、永久会员、冻结和解冻。命令行对应操作为 `invite`、`grant`、`cancel`、`permanent`、`freeze` 和 `unfreeze`。变更必须填写原因。后台不提供明文查看、代解锁或代清空。

## 公开注册前

- 将域名接入可信 HTTPS 反向代理，转发到部署主机的回环端口。禁止直接暴露容器端口。为 SSE 关闭响应缓冲，允许长连接。限制请求大小、并发和邮件请求频率。仅信任指定的反向代理提供的真实客户端地址，避免所有用户共用一个限流标识。禁用请求正文、认证头和授权参数记录。
- 配置 `AIPP_SYNC_BASE_URL` 为准确的 HTTPS 源站，不带子路径。客户端构建设置 `VITE_AIPP_MEMBER_URL`，或在会员服务地址中填写相同源站。校验浏览器登录回环、退出、设备移除与失效会话。
- 在 Resend [验证发件域名](https://resend.com/docs/dashboard/domains/introduction)。用服务器机密配置设置 `AIPP_SYNC_RESEND_KEY` 和 `AIPP_SYNC_MAIL_FROM`，运行时通过 [发送接口](https://resend.com/docs/api-reference/emails/send-email) 发送验证码。勿将密钥写入前端。先测试常用邮箱投递、退信、限流和密码重置，再设置 `AIPP_SYNC_PUBLIC_REGISTRATION=true` 并重新部署。关闭该开关后仍可发放定向邀请。
- `AIPP_SYNC_FREE_BYTES`、`AIPP_SYNC_MEMBER_BYTES`、`AIPP_SYNC_FREE_DEVICES` 分别设置普通容量、会员容量与普通设备上限。容量使用十进制字节。每 6 小时清理加密空间超过 30 天的非当前变更，也可用 `compact` 命令处理一批。不要直接清空同步日志或按消息日期删除对象。
- 上线前实施异机加密备份、恢复演练、空间隔离和权限复核。备份需单独保护邮箱和元数据。监控物理磁盘、同步积压、异常版本增长、邮件失败及接口错误。恢复时处理备份后的清空与撤销操作，防止旧会话恢复访问。数据库已有加密空间时禁止降级到不能识别加密边界的旧服务。

## 自建升级

升级所有参与设备并备份原库后，再启动新版自建服务。自建不开启 `AIPP_SYNC_MEMBERS`，仍然使用访问令牌。对空账号执行加密初始化后，旧版客户端不能读写该空间。具有旧版业务数据的账号拒绝直接初始化，须使用独立新空间，避免静默把旧版数据当成已加密数据。现有令牌与空间密钥不可互相替代。
