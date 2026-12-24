"""Member-only management. Public endpoints accept deliveries, never member tokens."""
from __future__ import annotations

import hashlib
import hmac
import json
import os
import secrets
import time
from pathlib import Path
from typing import Literal
from urllib.parse import parse_qsl
from uuid import uuid4

from cryptography.fernet import Fernet
from fastapi import APIRouter, Depends, HTTPException, Request
from pydantic import BaseModel, Field
from sqlalchemy import delete, func, select, update
from sqlalchemy.orm import Session
from starlette.concurrency import run_in_threadpool

from app.auth import AuthContext, require_auth, require_device_id
from app.config import Settings, get_settings
from app.db import get_db, token_hash
from app.membership import devices, lock_account
from app.models import SyncDevice, Webhook, WebhookEvent, WebhookUsage
from app.services import webhook_quota as quota
from app.services.webhook_quota import DAY, discard_pending

router = APIRouter(tags=["webhooks"])



def cipher(settings: Settings) -> Fernet:
    if settings.webhook_key:
        return Fernet(settings.webhook_key.encode())
    if settings.database_url in ("sqlite://", "sqlite:///:memory:"):
        return Fernet(Fernet.generate_key())
    if not settings.database_url.startswith("sqlite:///"):
        raise RuntimeError("Configure AIPP_SYNC_WEBHOOK_KEY for the webhook inbox")
    # Persist independently of the database, including across container restarts.
    path = Path(settings.database_url.removeprefix("sqlite:///") + ".webhook-key")
    try:
        with os.fdopen(os.open(path, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600), "wb") as f:
            f.write(Fernet.generate_key())
    except FileExistsError:
        pass
    return Fernet(path.read_bytes())


def expire(db: Session):
    now = int(time.time())
    db.execute(delete(WebhookUsage).where(WebhookUsage.created < now - 32 * DAY))
    db.execute(delete(WebhookEvent).where(WebhookEvent.created < now - 7 * DAY))
    db.execute(update(WebhookEvent).where(
        WebhookEvent.status == "queued", WebhookEvent.created < now - DAY,
    ).values(status="expired", payload=None))
    db.execute(update(WebhookEvent).where(
        WebhookEvent.status == "running", WebhookEvent.created < now - 2 * DAY,
    ).values(status="interrupted"))


def pause_device(db: Session, account: str, device: str | None):
    scope = [Webhook.account_id == account]
    if device:
        scope.append(Webhook.device == device)
    db.execute(update(Webhook).where(*scope).values(enabled=False))
    discard_pending(db, select(Webhook.id).where(*scope))


def owner(auth: AuthContext = Depends(require_auth), device: str = Depends(require_device_id),
          db: Session = Depends(get_db)) -> AuthContext:
    if not auth.device or auth.device != device or db.info.get("paused_device"):
        raise HTTPException(403, "请用已登录的有效设备管理 Webhook")
    return auth


def owned(auth: AuthContext):
    return (Webhook.account_id == auth.account_id, Webhook.device == auth.device)


def view(hook: Webhook, auth: AuthContext):
    return dict(id=hook.id, assistant=hook.assistant, enabled=hook.enabled,
                local=hook.device == auth.device)


class Change(BaseModel):
    action: Literal["create", "secret", "rotate", "pause", "resume", "delete", "pause_all"]
    assistant: str = Field(default="", max_length=256)
    id: str = Field(default="", max_length=36)


@router.post("/v1/webhooks/manage")
def manage(body: Change, request: Request, auth: AuthContext = Depends(owner),
           db: Session = Depends(get_db), settings: Settings = Depends(get_settings)):
    lock_account(db, auth.account_id)
    _, policy, hooks, _ = quota.current(db, auth.account_id, settings)
    box = request.app.state.hook_cipher
    if body.action == "pause_all":
        pause_device(db, auth.account_id, auth.device)
        db.commit()
        return {}
    if body.action == "create":
        if not body.assistant.strip():
            raise HTTPException(422, "请选择执行助手")
        hook = db.scalar(select(Webhook).where(
            Webhook.account_id == auth.account_id, Webhook.assistant == body.assistant))
        if hook and hook.device != auth.device:
            device = db.get(SyncDevice, (auth.account_id, hook.device))
            if device and not device.revoked_at:
                raise HTTPException(409, "该助手已在另一台设备创建 Webhook")
            # Revoked devices cannot manage their old endpoint. A new explicit creation
            # must not retain its URL, credentials, pending work or delivery history.
            db.delete(hook)
            db.flush()
            hook = None
        if not hook:
            if len(hooks) >= policy.hooks:
                raise HTTPException(409, f"最多创建 {policy.hooks} 个 Webhook，请先删除不用的入口")
            hook = Webhook(id=str(uuid4()), account_id=auth.account_id, device=auth.device,
                           created_us=time.time_ns() // 1000,
                           assistant=body.assistant, secret=box.encrypt(secrets.token_urlsafe(32).encode()))
            db.add(hook)
            db.flush()
        result = view(hook, auth)
    else:
        hook = db.scalar(select(Webhook).where(*owned(auth), Webhook.id == body.id))
        if not hook:
            raise HTTPException(404, "本机未绑定此 Webhook")
        if body.action == "secret":
            return {"secret": box.decrypt(hook.secret).decode()}
        if body.action == "delete":
            db.delete(hook)
        elif body.action == "rotate":
            hook.secret = box.encrypt(secrets.token_urlsafe(32).encode())
            discard_pending(db, [hook.id])
        else:
            if body.action == "resume" and not hook.enabled and sum(h.enabled for h in hooks) >= policy.hooks:
                raise HTTPException(409, f"最多启用 {policy.hooks} 个 Webhook，请先暂停其他入口")
            hook.enabled = body.action == "resume"
            if not hook.enabled:
                discard_pending(db, [hook.id])
        result = view(hook, auth)
    db.commit()
    return result


@router.get("/v1/webhooks")
def listing(auth: AuthContext = Depends(owner), db: Session = Depends(get_db),
            settings: Settings = Depends(get_settings), summary: bool = False):
    user, policy, hooks, now = quota.current(db, auth.account_id, settings)
    totals, counts = quota.usage(db, user, policy, now)
    rows = [dict(**view(h, auth), used=counts.get(h.id, 0), events=[
        dict(id=e.id, created=e.created,
             status="expired" if e.created < now - DAY and e.status == "queued" else e.status)
        for e in db.execute(select(WebhookEvent.id, WebhookEvent.created, WebhookEvent.status)
                            .where(WebhookEvent.hook == h.id)
                            .order_by(WebhookEvent.queue_seq.desc()).limit(20))
    ]) for h in hooks]
    return {"hooks": rows, "quota": totals} if summary else rows


def verify(request: Request, key: bytes, raw: bytes):
    supported = {"authorization", "x-gitlab-token", "x-webhook-token", "x-hub-signature-256"}
    credentials = [(name.lower(), value) for name, value in request.headers.items()
                   if name.lower() in supported]
    if len(credentials) != 1:
        raise HTTPException(401, "需要一种有效的 Webhook 验证凭据")
    header, value = credentials[0]
    if header == "x-hub-signature-256":
        expected = b"sha256=" + hmac.new(key, raw, hashlib.sha256).hexdigest().encode()
    elif header == "authorization":
        expected = b"Bearer " + key
    else:
        expected = key
    if not hmac.compare_digest(expected, value.encode()):
        raise HTTPException(401, "Webhook 验证失败")


def parameters(pairs):
    result = {}
    for k, v in pairs:
        if k not in result:
            result[k] = v
        elif isinstance(result[k], list):
            result[k].append(v)
        else:
            result[k] = [result[k], v]
    return result


def envelope(request: Request, raw: bytes) -> bytes:
    mime = request.headers.get("content-type", "").split(";")[0].lower().strip()
    try:
        if mime == "application/x-www-form-urlencoded":
            body = parameters(parse_qsl(raw.decode(), keep_blank_values=True, errors="strict"))
        elif not raw:
            body = None
        elif mime == "application/json" or mime.endswith("+json"):
            body = json.loads(raw.decode())
        else:
            raise HTTPException(415, "请发送 JSON 或 URL 编码表单")
        return json.dumps(dict(
            event=request.headers.get("x-gitlab-event") or request.headers.get("x-github-event"),
            query=parameters(request.query_params.multi_items()), body=body,
        ), ensure_ascii=False, allow_nan=False, separators=(",", ":")).encode()
    except (ValueError, RecursionError) as err:
        raise HTTPException(400, "请求正文无效") from err


@router.post("/hooks/{hook_id}", status_code=202)
async def receive(hook_id: str, request: Request, db: Session = Depends(get_db),
                  settings: Settings = Depends(get_settings)):
    if int(request.headers["content-length"]) + len(request.scope["query_string"]) > max(settings.free_webhook_bytes, settings.member_webhook_bytes):
        raise HTTPException(413, "事件超过请求大小限制")
    raw = await request.body()
    return await run_in_threadpool(enqueue, hook_id, request, db, raw, settings)


def enqueue(hook_id: str, request: Request, db: Session, raw: bytes, settings: Settings):
    hook = db.get(Webhook, hook_id)
    if not hook or not hook.enabled:
        raise HTTPException(404, "Webhook 不可用")
    box = request.app.state.hook_cipher
    key = box.decrypt(hook.secret)
    verify(request, key, raw)
    data = envelope(request, raw)
    account = hook.account_id
    lock_account(db, account)
    user, policy, _, now = quota.current(db, account, settings)
    if len(raw) + len(request.scope["query_string"]) > policy.bytes:
        raise HTTPException(413, f"当前账号的请求上限为 {policy.bytes} 字节")
    hook = db.get(Webhook, hook_id, populate_existing=True)
    if not hook or not hook.enabled or not hmac.compare_digest(key, box.decrypt(hook.secret)):
        raise HTTPException(403, "Webhook 已变更")
    eligible = devices(db, account)
    if not policy.paid:
        eligible = eligible[:settings.free_devices]
    if not any(device.id == hook.device for device in eligible):
        raise HTTPException(403, "接收设备或账号不可用")
    event_key = next((request.headers[k] for k in (
        "webhook-id", "idempotency-key", "x-github-delivery",
    ) if request.headers.get(k)), str(uuid4()))
    delivery = token_hash(event_key)
    digest = hashlib.sha256(data).hexdigest()
    old = db.scalar(select(WebhookEvent).where(
        WebhookEvent.hook == hook_id, WebhookEvent.delivery == delivery))
    if old:
        if old.digest != digest:
            raise HTTPException(409, "同一投递编号的内容不一致")
        return {"id": old.id}
    event_id = str(uuid4())
    quota.charge(db, user, policy, now, event_id, hook_id)
    device_id = hook.device
    # The account write lock serializes arrivals across all of its hooks. The
    # indexed maximum can coincide across accounts, which never share a queue.
    queue_seq = (db.scalar(select(func.max(WebhookEvent.queue_seq))) or 0) + 1
    db.add(WebhookEvent(id=event_id, hook=hook_id, delivery=delivery, digest=digest,
                        queue_seq=queue_seq, created=now, status="queued", payload=box.encrypt(data)))
    db.commit()
    request.app.state.notify_hub.publish_threadsafe(account, 0, device_id, kind="webhook_ready")
    return {"id": event_id}


@router.get("/v1/webhooks/next")
def next_event(auth: AuthContext = Depends(owner), settings: Settings = Depends(get_settings),
               db: Session = Depends(get_db)):
    quota.current(db, auth.account_id, settings)
    item = db.execute(select(WebhookEvent.id, Webhook.id.label("hook"), Webhook.assistant)
        .join(Webhook).where(*owned(auth), Webhook.enabled.is_(True),
            WebhookEvent.status == "queued", WebhookEvent.created >= int(time.time()) - DAY)
        .order_by(WebhookEvent.queue_seq).limit(1)).first()
    return dict(item._mapping) if item else None


class Report(BaseModel):
    status: Literal["running", "delivered", "silent", "failed", "delivery_failed", "interrupted"]


@router.post("/v1/webhooks/events/{event_id}")
def report(event_id: str, body: Report, request: Request, auth: AuthContext = Depends(owner),
           db: Session = Depends(get_db)):
    lock_account(db, auth.account_id)
    if body.status == "running":
        user, policy, _, now = quota.current(db, auth.account_id, request.app.state.settings)
    event = db.scalar(select(WebhookEvent).join(Webhook).where(*owned(auth), WebhookEvent.id == event_id))
    if not event:
        raise HTTPException(404, "未找到本机事件")
    result = {}
    if body.status == "running":
        if (event.status != "queued" or event.created < int(time.time()) - DAY
                or not db.get(Webhook, event.hook).enabled):
            raise HTTPException(409, "事件已处理、暂停或过期")
        result["input"] = json.loads(request.app.state.hook_cipher.decrypt(event.payload))
        receipt = db.get(WebhookUsage, event.id)
        if receipt and receipt.warning and receipt.created >= quota.month_start(now):
            totals, _ = quota.usage(db, user, policy, now)
            if totals["used"] * 100 >= policy.monthly * receipt.warning:
                result["quota_warning"] = receipt.warning
        event.payload = None
    elif event.status not in ("running", body.status) and not (
            event.status == "delivery_failed" and body.status == "delivered"):
        raise HTTPException(409, "事件状态已变更")
    event.status = body.status
    db.commit()
    return result
