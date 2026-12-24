from __future__ import annotations

from dataclasses import dataclass
from datetime import UTC, datetime

from fastapi import Depends, Header, HTTPException, Request, status
from sqlalchemy import select
from sqlalchemy.orm import Session

from app.db import get_db, token_hash
from app.models import DeviceSession, Member, SyncDevice, SyncToken
from app.config import Settings, get_settings
from app.membership import benefits, devices


@dataclass(frozen=True)
class AuthContext:
    account_id: str
    token_id: str
    device: str | None = None


def require_auth(request: Request, db: Session = Depends(get_db),
                 settings: Settings = Depends(get_settings)) -> AuthContext:
    authorization = request.headers.get("Authorization", "")
    scheme, _, token = authorization.partition(" ")
    if scheme.lower() != "bearer" or not token:
        raise HTTPException(status_code=status.HTTP_401_UNAUTHORIZED, detail="missing bearer token")

    row = db.scalar(
        select(SyncToken).where(SyncToken.token_hash == token_hash(token), SyncToken.revoked_at.is_(None))
    )
    if row is None:
        raise HTTPException(status_code=status.HTTP_401_UNAUTHORIZED, detail="invalid bearer token")
    if row.expires_at is not None:
        now = datetime.now(UTC)
        expires_at = row.expires_at if row.expires_at.tzinfo else row.expires_at.replace(tzinfo=UTC)
        db.info["auth_until"] = expires_at.timestamp()
        if expires_at <= now:
            raise HTTPException(status_code=status.HTTP_401_UNAUTHORIZED, detail="token expired")
    if settings.members:
        session = db.get(DeviceSession, row.id)
        user = db.scalar(select(Member).where(Member.account_id == row.account_id))
        if not session or not user or not user.enabled or session.expires <= int(datetime.now(UTC).timestamp()):
            raise HTTPException(401, "会话不可用")
        deadline = min(db.info.get("auth_until", session.expires), session.expires)
        if user.expires > datetime.now(UTC).timestamp():
            deadline = min(deadline, user.expires)
        db.info["auth_until"] = deadline
        limit = benefits(user, settings)[1]
        active = devices(db, row.account_id)
        if session.device_id not in [d.id for d in active]:
            raise HTTPException(401, "设备已撤销")
        if limit and session.device_id not in [d.id for d in active[:limit]]:
            db.info["paused_device"] = True
            if request.method != "GET" and request.url.path != "/member/disconnect":
                raise HTTPException(403, "当前设备名额已暂停，请管理设备")
        return AuthContext(row.account_id, row.id, session.device_id)
    return AuthContext(account_id=row.account_id, token_id=row.id)


def ensure_device(
    db: Session,
    auth: AuthContext,
    device_id: str,
    device_name: str | None = None,
) -> SyncDevice:
    if auth.device and auth.device != device_id:
        raise HTTPException(403, "设备与授权不匹配")
    now = datetime.now(UTC)
    device = db.scalar(
        select(SyncDevice).where(
            SyncDevice.account_id == auth.account_id,
            SyncDevice.id == device_id,
        )
    )
    if device is None:
        device = SyncDevice(
            id=device_id,
            account_id=auth.account_id,
            name=device_name or device_id,
            created_at=now,
            last_seen_at=now,
            revoked_at=None,
        )
        db.add(device)
        db.flush()
        return device

    if device.revoked_at is not None:
        raise HTTPException(status_code=status.HTTP_403_FORBIDDEN, detail="device revoked")

    if device_name and device.name != device_name and not auth.device:
        device.name = device_name
    if not auth.device or not db.info.get("paused_device"):
        device.last_seen_at = now
    db.flush()
    return device


def require_device_id(x_aipp_device_id: str | None = Header(default=None)) -> str:
    if not x_aipp_device_id:
        raise HTTPException(status_code=status.HTTP_400_BAD_REQUEST, detail="missing X-AIPP-Device-ID")
    return x_aipp_device_id

