"""Webhook limits are shared across the member's devices and sync spaces."""
from dataclasses import asdict, dataclass
from datetime import datetime, timedelta, timezone
import time

from fastapi import HTTPException
from sqlalchemy import func, select, update
from sqlalchemy.orm import Session

from app.config import Settings
from app.membership import lock_account
from app.models import Member, SyncDevice, Webhook, WebhookEvent, WebhookUsage

DAY = 86400
BEIJING = timezone(timedelta(hours=8))


@dataclass(frozen=True)
class Limits:
    paid: bool
    hooks: int
    monthly: int
    minute: int
    pending: int
    bytes: int


def limits(user: Member, settings: Settings, now: int) -> Limits:
    if user.expires == -1 or user.expires > now:
        return Limits(True, settings.member_webhook_hooks, settings.member_webhook_monthly,
                      settings.member_webhook_minute, settings.member_webhook_pending, settings.member_webhook_bytes)
    return Limits(False, settings.free_webhook_hooks, settings.free_webhook_monthly,
                  settings.free_webhook_minute, settings.free_webhook_pending, settings.free_webhook_bytes)


def month_start(now: int) -> int:
    local = datetime.fromtimestamp(now, BEIJING)
    return int(local.replace(day=1, hour=0, minute=0, second=0, microsecond=0).timestamp())


def active_hooks(db: Session, account: str):
    return list(db.scalars(select(Webhook).join(SyncDevice,
        (SyncDevice.account_id == Webhook.account_id) & (SyncDevice.id == Webhook.device)
    ).where(Webhook.account_id == account, SyncDevice.revoked_at.is_(None))
        .order_by(Webhook.created_us, Webhook.id)))


def discard_pending(db: Session, ids):
    db.execute(update(WebhookEvent).where(
        WebhookEvent.hook.in_(ids), WebhookEvent.status == "queued",
    ).values(status="cancelled", payload=None))


def reconcile(db: Session, hooks: list[Webhook], cap: int) -> bool:
    excess = [h for h in hooks if h.enabled][cap:]
    if not excess:
        return False
    for hook in excess:
        hook.enabled = False
    discard_pending(db, [h.id for h in excess])
    db.flush()
    return True


def current(db: Session, account: str, settings: Settings):
    user = db.scalar(select(Member).where(Member.account_id == account))
    if not user or not user.enabled:
        raise HTTPException(403, "账号不可用")
    now = int(time.time())
    policy = limits(user, settings, now)
    hooks = active_hooks(db, account)
    if reconcile(db, hooks, policy.hooks):
        # Persist the downgrade even if the triggering operation is rejected.
        db.commit()
        lock_account(db, account)
        return current(db, account, settings)
    return user, policy, hooks, now


def usage(db: Session, user: Member, policy: Limits, now: int):
    counts = dict(db.execute(select(WebhookUsage.hook, func.count())
        .where(WebhookUsage.member == user.email, WebhookUsage.created >= month_start(now))
        .group_by(WebhookUsage.hook)).all())
    return {**asdict(policy), "used": sum(counts.values()), "month": month_start(now)}, counts


def charge(db: Session, user: Member, policy: Limits, now: int, event_id: str, hook: str):
    receipts = select(func.count()).select_from(WebhookUsage).where(WebhookUsage.member == user.email)
    used = db.scalar(receipts.where(WebhookUsage.created >= month_start(now)))
    if used >= policy.monthly:
        raise HTTPException(429, "本月 Webhook 调用次数已用完，北京时间下月 1 日重置")
    if db.scalar(receipts.where(WebhookUsage.created > now - 60)) >= policy.minute:
        raise HTTPException(429, "Webhook 每分钟调用次数已达上限")
    pending = select(func.count()).select_from(WebhookEvent).join(Webhook).where(
        Webhook.account_id == user.account_id, WebhookEvent.status == "queued",
        WebhookEvent.created >= now - DAY)
    if db.scalar(pending) >= policy.pending:
        raise HTTPException(429, "Webhook 待处理事件已达上限")
    warning = 0
    if used + 1 == policy.monthly:
        warning = 100
    elif used * 5 < policy.monthly * 4 <= (used + 1) * 5:
        warning = 80
    db.add(WebhookUsage(id=event_id, member=user.email, hook=hook, created=now, warning=warning))
