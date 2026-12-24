"""Account lifecycle and per-device credentials. No space keys enter this module."""
import base64
import hashlib
import hmac
import re
import secrets
import time
from app.services.notify import invalidate_after_commit
from datetime import UTC, datetime, timedelta
from uuid import uuid4

from fastapi import HTTPException
from sqlalchemy import delete, func, select, update
from sqlalchemy.orm import Session

from app.config import Settings
from app.db import token_hash
from app.models import ArchivedSpace, DeviceSession, Member, Space, SyncAccount, SyncDevice, SyncToken, Ticket


def now() -> int:
    return int(time.time())


def email_address(value: str) -> str:
    address = value.strip().lower()
    if not re.fullmatch(r"[^\s@<>]+@[^\s@<>]+\.[^\s@<>]+", address) or len(address) > 254:
        raise HTTPException(400, "请输入有效的邮箱地址")
    return address


def password_hash(password: str, salt: str | None = None) -> str:
    if not 10 <= len(password) <= 256:
        raise HTTPException(400, "密码应为 10 到 256 个字符")
    salt = salt or secrets.token_hex(16)
    digest = hashlib.scrypt(password.encode(), salt=bytes.fromhex(salt), n=2**15,
                            r=8, p=3, maxmem=64 * 1024**2)
    return salt + "." + digest.hex()


def check_password(user: Member | None, password: str):
    current = user.password if user else "0" * 32
    candidate = password_hash(password, current.split(".")[0])
    if not hmac.compare_digest(current, candidate) or not user or not user.enabled:
        raise HTTPException(403, "邮箱、密码或账号状态不正确")


def create_member(db: Session, email: str, password: str) -> Member:
    address = email_address(email)
    encoded = password_hash(password)
    space = str(uuid4())
    db.add(SyncAccount(id=space, created_at=datetime.now(UTC)))
    db.flush()
    db.add(Space(account_id=space, generation=str(uuid4())))
    user = Member(email=address, account_id=space, password=encoded, created=now())
    db.add(user)
    db.flush()
    return user


def issue(db: Session, email: str, purpose: str, ttl: int, **data) -> str:
    raw = secrets.token_urlsafe(32)
    db.execute(delete(Ticket).where(Ticket.expires <= now()))
    db.add(Ticket(digest=token_hash(raw), purpose=purpose, email=email,
                  expires=now() + ttl, data=data))
    db.flush()
    return raw


def ticket(db: Session, raw: str, purpose: str, consume=True) -> Ticket:
    row = db.get(Ticket, token_hash(raw))
    if not row or row.expires <= now() or row.purpose != purpose:
        raise HTTPException(401, "授权无效或已过期，请重新登录")
    if consume:
        count = db.execute(delete(Ticket).where(Ticket.digest == row.digest)).rowcount
        if count != 1:
            raise HTTPException(401, "授权已使用")
    return row


def member(db: Session, email: str) -> Member:
    user = db.get(Member, email)
    if not user or not user.enabled:
        raise HTTPException(403, "账号不可用")
    return user


def benefits(user: Member, settings: Settings) -> tuple[int, int | None]:
    if user.expires == -1 or user.expires > now():
        return settings.member_bytes, None
    return settings.free_bytes, settings.free_devices


def archived_bytes(db: Session, email: str) -> int:
    return db.scalar(select(func.sum(Space.used)).join(
        ArchivedSpace, ArchivedSpace.account_id == Space.account_id
    ).where(ArchivedSpace.email == email)) or 0


def lock_account(db: Session, account: str):
    # Acquire a write lock before counting devices or changing session state.
    db.execute(update(SyncAccount).where(SyncAccount.id == account)
               .values(created_at=SyncAccount.created_at))


def devices(db: Session, account: str) -> list[SyncDevice]:
    return list(db.scalars(select(SyncDevice).where(
        SyncDevice.account_id == account, SyncDevice.revoked_at.is_(None)
    ).order_by(SyncDevice.last_seen_at.desc(), SyncDevice.id)))


def revoke_sessions(db: Session, account: str, device_id: str | None):
    invalidate_after_commit(db, account, device_id)
    tokens = update(SyncToken).where(SyncToken.account_id == account, SyncToken.revoked_at.is_(None))
    if device_id is not None:
        tokens = tokens.where(SyncToken.id.in_(
            select(DeviceSession.token_id).where(DeviceSession.device_id == device_id)))
    db.execute(tokens.values(revoked_at=datetime.now(UTC)))


def revoke(db: Session, account: str, device_id: str | None = None):
    from app.routes.webhooks import pause_device
    pause_device(db, account, device_id)
    revoke_sessions(db, account, device_id)
    entries = update(SyncDevice).where(SyncDevice.account_id == account)
    if device_id is not None:
        entries = entries.where(SyncDevice.id == device_id)
    db.execute(entries.values(revoked_at=datetime.now(UTC)))


def authorize(db: Session, settings: Settings, code: str, verifier: str) -> dict:
    grant = ticket(db, code, "desktop")
    expected = base64.urlsafe_b64encode(hashlib.sha256(verifier.encode()).digest()).decode().rstrip("=")
    if not hmac.compare_digest(grant.data["challenge"], expected):
        raise HTTPException(401, "授权校验失败")
    user = member(db, grant.email)
    account = user.account_id
    lock_account(db, account)
    device_id = grant.data["device"]
    limit = benefits(user, settings)[1]
    active = devices(db, account)
    if limit and len(active) >= limit and device_id not in [d.id for d in active[:limit]]:
        raise HTTPException(409, "设备名额已满，请在账号中心移除旧设备后重新登录")
    stamp = datetime.now(UTC)
    # Replacing credentials must keep an active device's inbox and pause state.
    # A previously revoked device stays paused until the owner resumes its hooks.
    revoke_sessions(db, account, device_id)
    device = db.get(SyncDevice, (account, device_id))
    if not device:
        device = SyncDevice(account_id=account, id=device_id, created_at=stamp)
        db.add(device)
    device.name = grant.data["name"]
    device.last_seen_at = stamp
    device.revoked_at = None
    token = SyncToken(id=str(uuid4()), name="desktop", account_id=account, created_at=stamp)
    session = DeviceSession(token_id=token.id, device_id=device_id, expires=now() + 30 * 86400)
    return rotate(db, token, session, user)


def rotate(db: Session, token: SyncToken, session: DeviceSession, user: Member) -> dict:
    access, refresh = secrets.token_urlsafe(32), secrets.token_urlsafe(48)
    token.token_hash = token_hash(access)
    token.expires_at = datetime.now(UTC) + timedelta(minutes=30)
    session.refresh_hash = token_hash(refresh)
    db.add(token)
    db.flush()
    db.add(session)
    db.commit()
    return dict(access=access, refresh=refresh, email=user.email,
                account_id=user.account_id, expires=now() + 1800)


def refresh_session(db: Session, raw: str) -> dict:
    digest = token_hash(raw)
    row = db.scalar(select(DeviceSession).where(DeviceSession.refresh_hash == digest))
    if not row or row.expires <= now():
        raise HTTPException(401, "请重新登录")
    if db.execute(update(DeviceSession).where(DeviceSession.refresh_hash == digest)
                  .values(refresh_hash=token_hash(secrets.token_urlsafe(32)))).rowcount != 1:
        raise HTTPException(401, "请重新登录")
    token = db.get(SyncToken, row.token_id, populate_existing=True)
    if not token or token.revoked_at:
        raise HTTPException(401, "设备已移除")
    user = db.scalar(select(Member).where(Member.account_id == token.account_id))
    if not user or not user.enabled:
        raise HTTPException(403, "账号不可用")
    invalidate_after_commit(db, user.account_id, row.device_id)
    return rotate(db, token, row, user)
