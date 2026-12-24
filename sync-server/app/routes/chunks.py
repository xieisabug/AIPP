"""Bounded ciphertext transfers. Only the normal push transaction can publish a change."""
import base64
import re
from hashlib import sha256

from fastapi import APIRouter, Depends, HTTPException, Query, Request, Response
from sqlalchemy import delete, func, select, update
from sqlalchemy.orm import Session

from app.auth import AuthContext, ensure_device, require_auth, require_device_id
from app.db import get_db
from app.membership import lock_account, now
from app.models import Space, SyncChange, UploadPart
from app.routes.transition import check_writable
from app.schemas import PushEvent

router = APIRouter(prefix="/v1/sync/chunks")
PART = 4 * 1024 * 1024
MAX_BOX = 128 * 1024 * 1024
LEASE = 24 * 3600


def scope(request: Request, db: Session, auth: AuthContext, device: str) -> str:
    space = db.get(Space, auth.account_id)
    if not space or not space.proof or space.generation != request.headers.get("X-AIPP-Space"):
        raise HTTPException(409, "同步空间已变更，请重新解锁")
    ensure_device(db, auth, device)
    return space.generation


def parts(account, generation, device, digest):
    if not re.fullmatch("[a-f0-9]{64}", digest):
        raise HTTPException(400, "无效的密文摘要")
    return (UploadPart.account_id == account, UploadPart.generation == generation,
            UploadPart.device_id == device, UploadPart.digest == digest)


def progress(db, filters, total):
    last = db.execute(select(UploadPart.offset, UploadPart.total, func.length(UploadPart.data))
                      .where(*filters, UploadPart.expires > now())
                      .order_by(UploadPart.offset.desc()).limit(1)).first()
    if not last:
        return 0
    if last.total != total:
        raise HTTPException(409, "分块总长度不一致")
    return last.offset + last[2]


@router.get("/upload/{digest}")
def uploaded(digest: str, request: Request, total: int = Query(ge=29, le=MAX_BOX),
             auth: AuthContext = Depends(require_auth), device: str = Depends(require_device_id),
             db: Session = Depends(get_db)):
    generation = scope(request, db, auth, device)
    offset = progress(db, parts(auth.account_id, generation, device, digest), total)
    db.commit()
    return {"offset": offset}


async def bounded_part(request: Request) -> bytes:
    data = bytearray()
    async for chunk in request.stream():
        if len(data) + len(chunk) > PART:
            raise HTTPException(413, "密文分块过大")
        data.extend(chunk)
    return bytes(data)


@router.put("/upload/{digest}")
def upload(digest: str, request: Request, offset: int = Query(ge=0, lt=MAX_BOX),
           total: int = Query(ge=29, le=MAX_BOX), auth: AuthContext = Depends(require_auth),
           device: str = Depends(require_device_id), db: Session = Depends(get_db),
           data: bytes = Depends(bounded_part)):
    if offset % PART or offset >= total or len(data) != min(PART, total - offset):
        raise HTTPException(400, "密文分块位置或长度错误")
    lock_account(db, auth.account_id)
    check_writable(db, auth.account_id)
    generation = scope(request, db, auth, device)
    filters = parts(auth.account_id, generation, device, digest)
    db.execute(delete(UploadPart).where(UploadPart.expires <= now()))
    current = progress(db, filters, total)
    if offset < current:
        prior = db.scalar(select(UploadPart.data).where(*filters, UploadPart.offset == offset))
        if prior != data:
            raise HTTPException(409, "重复分块内容不一致")
        db.commit()
        return {"offset": offset + len(data)}
    if offset != current:
        raise HTTPException(409, "请重新读取上传进度")
    # Limit uncommitted storage independently from the final membership quota.
    used = db.scalar(select(func.sum(func.length(UploadPart.data))).where(
        UploadPart.account_id == auth.account_id)) or 0
    if used + len(data) > 2 * MAX_BOX:
        raise HTTPException(413, "暂存空间已满，请稍后重试")
    expires = now() + LEASE
    db.execute(update(UploadPart).where(*filters).values(expires=expires))
    db.add(UploadPart(account_id=auth.account_id, generation=generation, device_id=device,
                      digest=digest, offset=offset, total=total, data=data, expires=expires))
    db.commit()
    return {"offset": offset + len(data)}


def assemble(db: Session, space: Space, device: str, event: PushEvent):
    """Resolve a reference within the authenticated push transaction, including lost ACKs."""
    fields = event.payload.fields if event.payload else {}
    if "upload" not in fields:
        return
    digest = fields.pop("upload")
    if not isinstance(digest, str) or "box" in fields or event.operation != "upsert":
        raise HTTPException(400, "无效的上传引用")
    filters = parts(space.account_id, space.generation, device, digest)
    rows = db.scalars(select(UploadPart).where(*filters, UploadPart.expires > now())
                      .order_by(UploadPart.offset))
    data = bytearray()
    total = 0
    for row in rows:
        if row.offset != len(data) or row.total > MAX_BOX:
            raise HTTPException(409, "密文分块缺失")
        total = row.total
        data.extend(row.data)
    if not data:
        # The transaction may have committed before the device received its receipt.
        previous = db.scalar(select(SyncChange).where(
            SyncChange.account_id == space.account_id, SyncChange.event_id == event.event_id,
            SyncChange.device_id == device, SyncChange.object_type == "sealed.v1"))
        if previous:
            data = base64.b64decode(previous.payload_json["fields"]["box"], validate=True)
            total = len(data)
    if not data or len(data) != total or sha256(data).hexdigest() != digest:
        raise HTTPException(409, "密文分块未完成或校验失败")
    fields["box"] = base64.b64encode(data).decode("ascii")
    db.execute(delete(UploadPart).where(*filters))


@router.get("/download/{seq}")
def download(seq: int, request: Request, offset: int = Query(ge=0, lt=MAX_BOX),
             auth: AuthContext = Depends(require_auth), device: str = Depends(require_device_id),
             db: Session = Depends(get_db)):
    scope(request, db, auth, device)
    payload = db.scalar(select(SyncChange.payload_json).where(
        SyncChange.account_id == auth.account_id, SyncChange.seq == seq,
        SyncChange.object_type == "sealed.v1"))
    if not payload:
        raise HTTPException(404, "变更已更新，请重新拉取")
    box = payload["fields"]["box"]
    # Only decode the requested range, aligned to a complete base64 quantum.
    if offset % PART or offset // 3 * 4 >= len(box):
        raise HTTPException(416, "无效的下载位置")
    encoded = box[offset // 3 * 4:(offset + PART + 2) // 3 * 4]
    data = base64.b64decode(encoded, validate=True)[offset % 3:offset % 3 + PART]
    if not data:
        raise HTTPException(416, "无效的下载位置")
    db.commit()
    return Response(data, media_type="application/octet-stream",
                    headers={"Cache-Control": "private, no-store", "X-AIPP-Part": sha256(data).hexdigest()})
