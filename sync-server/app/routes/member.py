from __future__ import annotations

import hashlib
import hmac
import json
import secrets
import threading
import urllib.request
from collections import deque
from pathlib import Path
from typing import Literal

from fastapi import APIRouter, Cookie, Depends, HTTPException, Query, Request, Response
from fastapi.responses import FileResponse
from pydantic import BaseModel, Field, StringConstraints
from typing import Annotated
from sqlalchemy import delete, func, select
from sqlalchemy.orm import Session

from app import membership as accounts
from app.member_admin import manage
from app.auth import require_auth, AuthContext
from app.config import Settings, get_settings
from app.db import get_db, token_hash
from app.models import (ArchivedSpace, DeviceSession, Member, ProactiveOwner, Space, SyncAccount,
                        SyncChange, SyncObject, Ticket, VaultRefreshClaim)
from app.schemas import SyncId
from app.models import FormerGeneration, MemberAudit, SpaceTransition, UploadPart, Webhook

router = APIRouter(prefix="/member")
assets = Path(__file__).parent.parent / "web"
_lock = threading.Lock()
_windows: dict[str, deque[int]] = {}


def throttle(key: str, count: int, seconds: int = 600):
    with _lock:
        stamp = accounts.now()
        if len(_windows) > 10000:
            stale = [k for k, q in _windows.items() if q[-1] < stamp - 3600]
            for k in stale:
                del _windows[k]
            if len(_windows) > 10000:
                raise HTTPException(429, "服务繁忙，请稍后再试")
        queue = _windows.setdefault(key, deque())
        while queue and queue[0] <= stamp - seconds:
            queue.popleft()
        if len(queue) >= count:
            raise HTTPException(429, "操作过于频繁，请稍后再试")
        queue.append(stamp)


def browser(request: Request, settings: Settings = Depends(get_settings)):
    if request.headers.get("origin") != settings.base_url.rstrip("/") or not request.headers.get(
        "content-type", "").startswith("application/json"):
        raise HTTPException(403, "请从官方登录页面操作")
    throttle("ip:" + request.client.host, 90)


def web_user(db: Session = Depends(get_db), aipp_session: str = Cookie("")) -> Member:
    return accounts.member(db, accounts.ticket(db, aipp_session, "web", False).email)


def operator(user: Member = Depends(web_user), db: Session = Depends(get_db),
             aipp_operator: str = Cookie(""), aipp_session: str = Cookie("")) -> Member:
    auth = accounts.ticket(db, aipp_operator, "console", False)
    if user.email != auth.email or auth.data.get("web") != token_hash(aipp_session):
        raise HTTPException(403, "管理授权无效")
    return user


class OperatorLogin(BaseModel):
    code: str = Field(max_length=128)
    password: str = Field(max_length=256)


@router.post("/admin/verify", dependencies=[Depends(browser)])
def verify_operator(body: OperatorLogin, response: Response, user: Member = Depends(web_user),
                    db: Session = Depends(get_db), aipp_session: str = Cookie(""),
                    settings: Settings = Depends(get_settings)):
    throttle("admin:" + user.email, 5)
    accounts.check_password(user, body.password)
    challenge = accounts.ticket(db, body.code, "operator")
    if challenge.email != user.email:
        raise HTTPException(403, "管理授权与当前账号不匹配")
    session = accounts.issue(db, user.email, "console", 900, web=token_hash(aipp_session))
    db.commit()
    response.set_cookie("aipp_operator", session, httponly=True, samesite="strict", max_age=900,
                        secure=settings.base_url.startswith("https://"), path="/member/admin")
    return {"ok": True}


def account_rows(db, query, settings):
    rows = []
    for user in db.scalars(query):
        devices = accounts.devices(db, user.account_id)
        rows.append(dict(email=user.email, enabled=user.enabled, expires=user.expires, created=user.created,
                         capacity=accounts.benefits(user, settings)[0],
                         used=db.get(Space, user.account_id).used + accounts.archived_bytes(db, user.email),
                         devices=len(devices),
                         seen=devices[0].last_seen_at if devices else None))
    return rows


@router.get("/admin/accounts")
def users(email: str = "", admin: Member = Depends(operator), db: Session = Depends(get_db),
          settings: Settings = Depends(get_settings)):
    query = select(Member).order_by(Member.created.desc()).limit(100)
    if email:
        query = query.where(Member.email == accounts.email_address(email))
    return account_rows(db, query, settings)


@router.get("/admin/directory")
def directory(view: Literal["accounts", "invites", "history"] = "accounts",
              status: Literal["all", "free", "paid", "permanent", "frozen"] = "all",
              search: str = Query("", max_length=254), page: int = Query(1, ge=1, le=1000000),
              admin: Member = Depends(operator), db: Session = Depends(get_db),
              settings: Settings = Depends(get_settings)):
    size = 12
    stamp = accounts.now()
    text = search.strip().lower()
    if view == "invites":
        query = select(Ticket.email, Ticket.expires).where(
            Ticket.purpose == "invite", Ticket.expires > stamp,
            Ticket.email.contains(text, autoescape=True)
        ).order_by(Ticket.expires.desc(), Ticket.email)
    elif view == "history":
        query = select(MemberAudit).where(
            MemberAudit.email.contains(text, autoescape=True)
        ).order_by(MemberAudit.id.desc())
    else:
        query = select(Member).where(Member.email.contains(text, autoescape=True))
        filters = {
            "free": (Member.expires >= 0) & (Member.expires <= stamp),
            "paid": Member.expires > stamp,
            "permanent": Member.expires == -1,
            "frozen": Member.enabled.is_(False),
        }
        if status != "all":
            query = query.where(filters[status])
        query = query.order_by(Member.created.desc(), Member.email)
    total = db.scalar(select(func.count()).select_from(query.order_by(None).subquery()))
    page = min(page, max(1, (total + size - 1) // size))
    query = query.offset((page - 1) * size).limit(size)
    if view == "invites":
        rows = [dict(email=email, expires=expires) for email, expires in db.execute(query)]
    elif view == "history":
        rows = [dict(email=item.email, action=item.action, created=item.created, actor=item.actor,
                     reason=item.detail.get("reason", "")) for item in db.scalars(query)]
    else:
        rows = account_rows(db, query, settings)
    return dict(rows=rows, total=total, page=page, size=size)


class Manage(BaseModel):
    email: str
    action: Literal["invite", "revoke-invite", "grant", "freeze", "unfreeze", "permanent", "cancel"]
    days: int | None = Field(None, ge=1, le=36500)
    reason: Annotated[str, StringConstraints(strip_whitespace=True, min_length=1, max_length=240)]


@router.post("/admin/accounts", dependencies=[Depends(browser)])
def change(body: Manage, admin: Member = Depends(operator), db: Session = Depends(get_db)):
    email = accounts.email_address(body.email)
    if email == admin.email and body.action == "freeze":
        raise HTTPException(400, "不能冻结当前操作账号")
    accounts.lock_account(db, admin.account_id)
    try:
        invite = manage(db, email, body.action, body.days, admin.email, body.reason)
    except ValueError as error:
        raise HTTPException(400, str(error)) from None
    db.commit()
    return {"invite": invite}


@router.get("")
def page():
    return FileResponse(assets / "member.html")


@router.get("/app.js")
def script():
    return FileResponse(assets / "member.js", media_type="text/javascript")


@router.get("/brand.png")
def brand():
    return FileResponse(assets / "brand.png", media_type="image/png")


@router.get("/app.css")
def style():
    return FileResponse(assets / "member.css", media_type="text/css")


@router.get("/config")
def config(settings: Settings = Depends(get_settings)):
    return {"registration": settings.public_registration, "mail": settings.email_ready}


class Credentials(BaseModel):
    email: str = Field(max_length=254)
    action: Literal["register", "password", "login", "reset", "invite"]
    password: str = Field("", max_length=256)
    code: str = Field("", max_length=128)


def send_mail(settings: Settings, email: str, code: str):
    data = json.dumps({"from": settings.mail_from, "to": [email], "subject": "AIPP 邮箱验证码",
                       "text": f"本次验证码为 {code}，10 分钟内有效。请勿分享验证码或同步密钥。"}).encode()
    req = urllib.request.Request("https://api.resend.com/emails", data=data, headers={
        "Content-Type": "application/json", "Authorization": f"Bearer {settings.resend_key}",
        "User-Agent": "AIPP-Sync/1"})
    try:
        with urllib.request.urlopen(req, timeout=10) as reply:
            if reply.status != 200:
                raise HTTPException(503, "暂时无法发送邮件")
    except OSError:
        raise HTTPException(503, "暂时无法发送邮件") from None


@router.post("/mail", dependencies=[Depends(browser)])
def send_code(body: Credentials, request: Request, settings: Settings = Depends(get_settings),
              db: Session = Depends(get_db)):
    email = accounts.email_address(body.email)
    if not settings.email_ready or body.action not in ("register", "login", "reset"):
        raise HTTPException(403, "邮件服务尚未启用")
    if body.action == "register" and not settings.public_registration:
        raise HTTPException(403, "尚未开放注册")
    throttle("mail:" + email, 1, 60)
    throttle("out:" + request.client.host, 20, 3600)
    code = f"{secrets.randbelow(1000000):06d}"
    purpose = "mail-" + body.action
    db.execute(delete(Ticket).where(Ticket.email == email, Ticket.purpose == purpose))
    digest = hmac.new(settings.resend_key.encode(), f"{purpose}:{email}:{code}".encode(),
                      hashlib.sha256).hexdigest()
    db.add(Ticket(email=email, digest=digest, purpose=purpose, expires=accounts.now() + 600, data={}))
    db.flush()
    send_mail(settings, email, code)
    db.commit()
    return {"ok": True}


@router.post("/login", dependencies=[Depends(browser)])
def login(body: Credentials, response: Response, settings: Settings = Depends(get_settings),
          db: Session = Depends(get_db)):
    email = accounts.email_address(body.email)
    throttle("login:" + email, 10)
    user = db.get(Member, email)
    if body.action == "password":
        accounts.check_password(user, body.password)
    elif body.action == "invite":
        invite = accounts.ticket(db, body.code, "invite")
        if invite.email != email or user:
            raise HTTPException(400, "邀请信息无效")
        user = accounts.create_member(db, email, body.password)
    else:
        if not settings.email_ready:
            raise HTTPException(403, "邮件服务尚未启用")
        purpose = "mail-" + body.action
        digest = hmac.new(settings.resend_key.encode(), f"{purpose}:{email}:{body.code}".encode(),
                          hashlib.sha256).hexdigest()
        used = db.execute(delete(Ticket).where(Ticket.digest == digest, Ticket.email == email,
                          Ticket.purpose == purpose, Ticket.expires > accounts.now())).rowcount
        if used != 1:
            raise HTTPException(401, "验证码错误或已过期")
        if body.action == "register" and settings.public_registration and not user:
            user = accounts.create_member(db, email, body.password)
        elif not user or not user.enabled or body.action == "register":
            raise HTTPException(403, "无法完成操作，请检查账号状态")
        elif body.action == "reset":
            user.password = accounts.password_hash(body.password)
            accounts.revoke(db, user.account_id)
            db.execute(delete(Ticket).where(Ticket.email == email))
    session = accounts.issue(db, email, "web", 3600)
    db.commit()
    response.set_cookie("aipp_session", session, httponly=True, samesite="strict",
                        secure=settings.base_url.startswith("https://"), path="/member", max_age=3600)
    return {"ok": True}


@router.post("/logout", dependencies=[Depends(browser)])
def logout(response: Response, aipp_session: str = Cookie(""), db: Session = Depends(get_db)):
    db.execute(delete(Ticket).where(Ticket.digest == token_hash(aipp_session), Ticket.purpose == "web"))
    db.commit()
    response.delete_cookie("aipp_session", path="/member")
    response.delete_cookie("aipp_operator", path="/member/admin")
    return {"ok": True}


@router.get("/me")
def profile(user: Member = Depends(web_user), db: Session = Depends(get_db),
            settings: Settings = Depends(get_settings)):
    space = db.get(Space, user.account_id)
    capacity, limit = accounts.benefits(user, settings)
    archives = db.execute(select(ArchivedSpace, Space).join(
        Space, Space.account_id == ArchivedSpace.account_id
    ).where(ArchivedSpace.email == user.email)).all()
    return dict(email=user.email, expires=user.expires, used=space.used + sum(s.used for _,s in archives),
                capacity=capacity, limit=limit, space=space.account_id,
                archives=[dict(id=s.account_id, used=s.used, archived=r.archived) for r,s in archives],
                devices=[dict(id=d.id, name=d.name, seen=d.last_seen_at)
                         for d in accounts.devices(db, user.account_id)])


class Remove(BaseModel):
    device: SyncId


@router.post("/remove", dependencies=[Depends(browser)])
def remove_device(body: Remove, user: Member = Depends(web_user), db: Session = Depends(get_db)):
    accounts.revoke(db, user.account_id, body.device)
    db.commit()
    return {"ok": True}


class Clear(BaseModel):
    confirm: str
    password: str = Field(max_length=256)
    current: str | None = None
    restore: str | None = None


@router.post("/transition-code", dependencies=[Depends(browser)])
def transition_code(body: Clear, user: Member = Depends(web_user), db: Session = Depends(get_db)):
    throttle("transition:" + user.email, 5)
    accounts.check_password(user, body.password)
    if body.current != user.account_id or body.confirm != user.email:
        raise HTTPException(409, "请重新核对当前空间")
    db.execute(delete(Ticket).where(Ticket.email == user.email, Ticket.purpose == "transition"))
    code = accounts.issue(db, user.email, "transition", 900, account=user.account_id)
    db.commit()
    return {"code":code}


@router.post("/restart", dependencies=[Depends(browser)])
def restart_space(body: Clear, user: Member = Depends(web_user), db: Session = Depends(get_db)):
    from datetime import UTC, datetime
    from uuid import uuid4
    throttle("restart:" + user.email, 5)
    accounts.check_password(user, body.password)
    accounts.lock_account(db, user.account_id)
    db.refresh(user)
    if body.confirm != user.email or body.current != user.account_id:
        raise HTTPException(409, "账号或当前空间不符，请刷新后重新确认")
    if body.restore:
        old = db.get(ArchivedSpace, body.restore)
        if not old or old.email != user.email:
            raise HTTPException(403, "找不到对应的历史空间")
        target = old.account_id
        db.delete(old)
    else:
        if not db.get(Space, user.account_id).proof:
            raise HTTPException(409, "当前空间尚未初始化")
        if len(list(db.scalars(select(ArchivedSpace).where(ArchivedSpace.email == user.email)))) >= 10:
            raise HTTPException(409, "请先整理历史空间")
        target = str(uuid4())
        db.add(SyncAccount(id=target, created_at=datetime.now(UTC)))
        db.flush()
        db.add(Space(account_id=target, generation=str(uuid4())))
    db.execute(delete(SpaceTransition).where(SpaceTransition.account_id == user.account_id))
    db.execute(delete(UploadPart).where(UploadPart.account_id == user.account_id))
    accounts.revoke(db, user.account_id)
    db.execute(delete(Ticket).where(Ticket.email == user.email))
    db.add(ArchivedSpace(account_id=user.account_id, email=user.email, archived=accounts.now()))
    user.account_id = target
    db.commit()
    return {"ok": True}


@router.post("/clear", dependencies=[Depends(browser)])
def clear(body: Clear, user: Member = Depends(web_user), db: Session = Depends(get_db)):
    from uuid import uuid4
    throttle("clear:" + user.email, 5)
    accounts.check_password(user, body.password)
    if body.confirm != user.email or body.current != user.account_id:
        raise HTTPException(400, "请输入当前账号邮箱")
    accounts.lock_account(db, user.account_id)
    db.refresh(user)
    if body.current != user.account_id:
        raise HTTPException(409, "空间已变化，请刷新")
    accounts.revoke(db, user.account_id)
    for model in (Webhook, UploadPart, SpaceTransition, FormerGeneration, VaultRefreshClaim, ProactiveOwner, SyncChange, SyncObject):
        db.execute(delete(model).where(model.account_id == user.account_id))
    db.execute(delete(Ticket).where(Ticket.email == user.email))
    space = db.get(Space, user.account_id)
    space.generation = str(uuid4())
    space.proof = None
    space.used = 0
    db.commit()
    return {"ok": True}


Challenge = Annotated[str, StringConstraints(pattern=r"^[a-zA-Z0-9_-]{43}$")]


class Grant(BaseModel):
    device: SyncId
    name: str = Field(min_length=1, max_length=80)
    challenge: Challenge


@router.post("/authorize", dependencies=[Depends(browser)])
def grant(body: Grant, user: Member = Depends(web_user), db: Session = Depends(get_db),
          settings: Settings = Depends(get_settings)):
    active = accounts.devices(db, user.account_id)
    limit = accounts.benefits(user, settings)[1]
    if limit and len(active) >= limit and body.device not in [d.id for d in active[:limit]]:
        raise HTTPException(409, "设备名额已满，请先移除不用的设备")
    code = accounts.issue(db, user.email, "desktop", 90, **body.model_dump())
    db.commit()
    return {"code": code}


class Exchange(BaseModel):
    code: str = Field(max_length=128)
    verifier: Challenge


@router.post("/exchange")
def exchange(body: Exchange, db: Session = Depends(get_db), settings: Settings = Depends(get_settings)):
    return accounts.authorize(db, settings, body.code, body.verifier)


class Refresh(BaseModel):
    refresh: str = Field(max_length=128)


@router.post("/refresh")
def refresh(body: Refresh, db: Session = Depends(get_db)):
    return accounts.refresh_session(db, body.refresh)


@router.post("/disconnect")
def disconnect(auth: AuthContext = Depends(require_auth), db: Session = Depends(get_db)):
    session = db.get(DeviceSession, auth.token_id)
    if not session:
        raise HTTPException(403, "无效的设备会话")
    accounts.revoke(db, auth.account_id, session.device_id)
    db.commit()
    return {"ok": True}
