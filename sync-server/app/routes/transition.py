"""Serialize a single space's writes while its trusted client re-encrypts current rows."""
import json
import secrets
from typing import Literal

from fastapi import APIRouter, Depends, HTTPException
from pydantic import BaseModel, Field
from sqlalchemy import delete, func, select, text
from sqlalchemy.exc import IntegrityError
from sqlalchemy.orm import Session

from app.auth import AuthContext, require_auth
from app.db import get_db
from app.membership import lock_account, now, ticket
from app.models import (FormerGeneration, Member, Space, SpaceTransition, StagedObject,
                        SyncChange, SyncDevice, SyncObject, SyncToken, UploadPart, VaultRefreshClaim)
from app.schemas import PushEvent
from app.services.cursor import latest_cursor
from app.services.merge import payload_hash, payload_to_dict, sealed_size, valid_envelope

router = APIRouter(prefix="/v1/space/transition")
LEASE = 900
# Leave room for the event wrapper within a 64 MiB request. Legacy rows
# expand to base64 once. Rotating an existing envelope preserves its size.
ENVELOPE_LIMIT = 64 * 1024 * 1024 - 64 * 1024
LEGACY_LIMIT = ENVELOPE_LIMIT * 3 // 4


class Row(BaseModel):
    seq: int
    event: PushEvent


class Request(BaseModel):
    account: str
    source: str | None
    generation: str = Field(pattern=r"^[0-9a-f-]{36}$")
    proof: str = Field(pattern=r"^[0-9a-f]{64}$")
    cursor: int | None = None
    code: str = Field(default="", max_length=128)
    receipt: str = ""
    rows: list[Row] = Field(default_factory=list, max_length=128)


def active(db, account):
    job = db.get(SpaceTransition, account)
    if job and job.expires <= now():
        db.delete(job)
        db.flush()
        return None
    return job


def check_writable(db: Session, account: str):
    if active(db, account):
        raise HTTPException(423, "该空间正在更换密钥，暂时只读，请稍后同步")


def count(db, table, account):
    return db.scalar(select(func.count()).select_from(table).where(table.account_id == account))


@router.get("")
def summary(auth: AuthContext = Depends(require_auth), db: Session = Depends(get_db)):
    job = db.get(SpaceTransition, auth.account_id)
    return dict(objects=count(db, SyncObject, auth.account_id),
                devices=db.scalar(select(func.count()).select_from(SyncDevice).where(
                    SyncDevice.account_id == auth.account_id, SyncDevice.revoked_at.is_(None))),
                generation=job.generation if job and job.expires > now() else None)


def start(db, auth, body):
    account = auth.account_id
    if body.cursor != latest_cursor(db, account):
        raise HTTPException(409, "请先完成最新一轮同步，再开始迁移")
    if db.get(FormerGeneration, body.generation) or db.scalar(select(Space).where(
            Space.generation == body.generation)):
        raise HTTPException(409, "不能重复使用旧密钥代次")
    grant = ticket(db, body.code, "transition")
    member = db.scalar(select(Member).where(Member.account_id == account))
    if grant.email != (member.email if member else account) or (member and grant.data.get("account") != account):
        raise HTTPException(403, "授权不属于此空间")
    claim = db.scalar(select(VaultRefreshClaim).join(SyncObject,
        (SyncObject.account_id == VaultRefreshClaim.account_id) &
        (SyncObject.object_id == VaultRefreshClaim.object_id) &
        (SyncObject.version == VaultRefreshClaim.version)).where(
            SyncObject.account_id == account, SyncObject.deleted_at.is_(None)).limit(1))
    if claim:
        raise HTTPException(409, "有凭据正在刷新，请完成同步或重新连接该应用")
    job = SpaceTransition(account_id=account, token_id=auth.token_id, generation=body.generation,
                          proof=body.proof, total=count(db, SyncObject, account), expires=now()+LEASE)
    db.add(job)
    db.flush()
    return job


def source_page(db, job):
    query = select(SyncChange.seq, SyncChange.event_id, SyncChange.device_id,
                   SyncChange.created_at, SyncObject.object_type, SyncObject.object_id,
                   SyncObject.version, SyncObject.payload_json, SyncObject.deleted_at).join_from(SyncChange, SyncObject,
        (SyncObject.account_id == SyncChange.account_id) &
        (SyncObject.object_id == SyncChange.object_id) &
        (SyncObject.object_type == SyncChange.object_type) &
        (SyncObject.version == SyncChange.version)).where(
            SyncChange.account_id == job.account_id, SyncChange.seq > job.cursor
        ).order_by(SyncChange.seq).limit(128).execution_options(yield_per=1)
    rows = []
    size = 0
    for row in db.execute(query):
        n = len(json.dumps(row.payload_json, ensure_ascii=False).encode())
        if rows and size+n > 4*1024*1024:
            break
        limit = ENVELOPE_LIMIT if row.object_type == "sealed.v1" else LEGACY_LIMIT
        if n > limit:
            raise HTTPException(413, "存在超过迁移上限的单个对象，原空间保持不变")
        rows.append(row)
        size += n
    if not rows and job.done < job.total:
        raise HTTPException(409, "快照缺少对应的变更，已停止迁移")
    return rows


def view(row, staged=False):
    return dict(seq=row.seq, event_id=row.event_id, device_id=row.device_id,
                object_id=row.object_id, object_type="sealed.v1" if staged else row.object_type,
                operation="delete" if row.deleted_at else "upsert", version=row.version,
                created_at=row.created_at, deleted_at=row.deleted_at, payload=row.payload_json)


def stage(db, job, incoming):
    original = source_page(db, job)
    if not original or len(original) != len(incoming):
        raise HTTPException(409, "请重新读取本批快照")
    db.execute(delete(StagedObject).where(StagedObject.account_id == job.account_id,
                                          StagedObject.seq > job.cursor))
    for row, item in zip(original, incoming, strict=True):
        event = item.event
        payload = payload_to_dict(event)
        if (row.seq != item.seq or row.version != (event.base_version or 0)+1
                or (row.deleted_at is not None) != (event.operation == "delete")
                or event.object_type != "sealed.v1" or not valid_envelope(event, payload)):
            raise HTTPException(409, "密文批次的序号、版本或删除状态不匹配")
        if row.object_type == "sealed.v1" and sealed_size(payload) > sealed_size(row.payload_json):
            raise HTTPException(409, "重新加密后对象大小异常，已停止暂存")
        db.add(StagedObject(account_id=job.account_id, seq=row.seq, object_id=event.object_id,
                            event_id=event.event_id, version=row.version, payload_json=payload,
                            payload_hash=payload_hash(payload, row.deleted_at),
                            size=0 if row.deleted_at else sealed_size(payload),
                            device_id=row.device_id, created_at=row.created_at, deleted_at=row.deleted_at))
    job.receipt = secrets.token_hex(32)
    try:
        db.flush()
    except IntegrityError:
        raise HTTPException(409, "密文对象或事件重复，请检查原数据") from None
    # Read the persisted representation, not the inbound request.
    saved = db.scalars(select(StagedObject).where(StagedObject.account_id == job.account_id,
                       StagedObject.seq > job.cursor).order_by(StagedObject.seq)
                       .execution_options(populate_existing=True))
    return dict(receipt=job.receipt, changes=[view(row, True) for row in saved])


def finish(db, job, space):
    account = job.account_id
    if (job.receipt or job.total != job.done or count(db, StagedObject, account) != job.total
            or count(db, SyncObject, account) != job.total or latest_cursor(db, account) != job.cursor):
        raise HTTPException(409, "快照未全部核验，原空间保留")
    used = db.scalar(select(func.sum(StagedObject.size)).where(StagedObject.account_id == account)) or 0
    if space:
        if used > space.used:
            raise HTTPException(409, "换钥后密文用量异常增加，原空间保留")
        db.add(FormerGeneration(account_id=account, generation=space.generation))
    else:
        space = Space(account_id=account)
        db.add(space)
    space.generation, space.proof, space.used = job.generation, job.proof, used
    for model in (UploadPart, VaultRefreshClaim, SyncChange, SyncObject):
        db.execute(delete(model).where(model.account_id == account))
    # Preserve each object's version and the original global sequence so other
    # accounts and offline devices retain their cursor and merge base.
    db.execute(text("""
        INSERT INTO sync_object(account_id,object_type,object_id,version,payload_json,
                                payload_hash,deleted_at,updated_at,updated_by_device_id)
        SELECT account_id,'sealed.v1',object_id,version,payload_json,payload_hash,
               deleted_at,created_at,device_id FROM space_staging WHERE account_id=:account
    """), {"account":account})
    db.execute(text("""
        INSERT INTO sync_change(seq,account_id,event_id,object_type,object_id,operation,
                                version,payload_json,deleted_at,device_id,created_at)
        SELECT seq,account_id,event_id,'sealed.v1',object_id,
               CASE WHEN deleted_at IS NULL THEN 'upsert' ELSE 'delete' END,
               version,payload_json,deleted_at,device_id,created_at
        FROM space_staging WHERE account_id=:account ORDER BY seq
    """), {"account":account})
    db.delete(job)


@router.post("/{operation}")
def transition(operation: Literal["start","page","stage","verify","commit","abort"], body: Request,
               auth: AuthContext = Depends(require_auth), db: Session = Depends(get_db)):
    account = auth.account_id
    if account != body.account:
        raise HTTPException(403, "账号不匹配")
    lock_account(db, account)
    token = db.get(SyncToken, auth.token_id, populate_existing=True)
    if not token or token.revoked_at:
        raise HTTPException(401, "设备授权已撤销")
    space = db.get(Space, account)
    if operation == "commit" and space and space.generation == body.generation and space.proof == body.proof:
        return {"ok":True}
    if (space.generation if space else None) != body.source:
        raise HTTPException(409, "原空间已变化")
    job = active(db, account)
    if operation == "start" and not job:
        job = start(db, auth, body)
    if not job or (job.generation,job.proof,job.token_id) != (body.generation,body.proof,auth.token_id):
        raise HTTPException(409, "迁移已过期或属于其他设备")
    job.expires = now()+LEASE
    result = {"ok":True}
    if operation == "start":
        result = dict(total=job.total, done=job.done)
    elif operation == "page":
        result = dict(changes=[view(row) for row in source_page(db, job)])
    elif operation == "stage":
        result = stage(db, job, body.rows)
    elif operation == "verify":
        if not job.receipt or not secrets.compare_digest(job.receipt, body.receipt):
            raise HTTPException(409, "回读批次已失效")
        n, cursor = db.execute(select(func.count(),func.max(StagedObject.seq)).where(
            StagedObject.account_id == account, StagedObject.seq > job.cursor)).one()
        if not n or not cursor:
            raise HTTPException(409, "缺少暂存批次")
        job.done += n
        job.cursor, job.receipt = cursor, None
        result = {"done":job.done}
    elif operation == "abort":
        db.delete(job)
    else:
        finish(db, job, space)
    db.commit()
    return result
