from __future__ import annotations

import base64
from hashlib import sha256

from fastapi import APIRouter, Depends, HTTPException, Query, Request
from sqlalchemy import inspect, select
from sqlalchemy.orm import Session

from app.auth import AuthContext, ensure_device, require_auth, require_device_id
from app.db import get_db
from app.models import Space, SyncChange
from app.schemas import PullChange, PullResponse
from app.services.provider_settings import CAPABILITY_HEADER, UPGRADE_REQUIRED, requires_ref_reader

router = APIRouter(prefix="/v1/sync", tags=["sync"])


@router.get("/pull", response_model=PullResponse)
def pull_changes(
    request: Request,
    cursor: int = Query(default=0, ge=0),
    limit: int = Query(default=500, ge=1, le=1000),
    max_bytes: int | None = Query(default=None, ge=4096, le=4 * 1024 * 1024),
    butler_history: bool = False,
    butler_history_v2: bool = False,
    butler_history_v3: bool = False,
    butler_history_v4: bool = False,
    butler_history_v5: bool = False,
    butler_history_v6: bool = False,
    butler_history_v7: bool = False,
    through: int | None = Query(default=None, ge=0),
    auth: AuthContext = Depends(require_auth),
    device_id: str = Depends(require_device_id),
    db: Session = Depends(get_db),
) -> PullResponse:
    # A pre-migration device can still pull from the original schema.
    space = db.get(Space, auth.account_id) if inspect(db.connection()).has_table("encrypted_space") else None
    if space and request.headers.get("X-AIPP-Space") != space.generation:
        raise HTTPException(409, "请解锁当前加密空间")
    ensure_device(db, auth, device_id)

    query = select(SyncChange).where(SyncChange.account_id == auth.account_id, SyncChange.seq > cursor)
    history_flags = (butler_history, butler_history_v2, butler_history_v3, butler_history_v4, butler_history_v5, butler_history_v6, butler_history_v7)
    history_version = max((v for v, enabled in enumerate(history_flags, start=1) if enabled), default=0)
    if history_version:
        kinds = (
            "assistant.appearance", "conversation.group_member", "conversation.group_message",
            "conversation.group_turn", "conversation.read_reply", "conversation.read_group_reply",
        )
        if history_version >= 2:
            kinds += ("assistant.skill", "assistant.prompt_param", "conversation.butler_memory",
                      "conversation.butler_main", "conversation.butler_goal")
        if history_version >= 3:
            kinds += ("conversation.proactive_item", "conversation.proactive_occurrence")
        if history_version >= 4:
            kinds += ("conversation.proactive_source",)
        if history_version >= 5:
            kinds += ("conversation.group_reaction",)
        if history_version >= 6:
            kinds += ("conversation.group_emoji",)
        if history_version >= 7:
            kinds += ("conversation.group_app_record", "conversation.group_app_receipt")
        query = query.where(SyncChange.object_type.in_(kinds))
    if through is not None:
        query = query.where(SyncChange.seq <= through)
    changes = []
    size = 96  # JSON wrapper, including a 64-bit cursor
    has_reference = False
    has_more = False
    rows = db.scalars(query.order_by(SyncChange.seq.asc()).limit(limit + 1)
                      .execution_options(yield_per=1))
    for row in rows:
        if len(changes) >= limit or has_reference:
            has_more = True
            break
        if request.headers.get(CAPABILITY_HEADER) != "1" and requires_ref_reader(row.object_type, row.payload_json):
            raise HTTPException(status_code=409, detail=UPGRADE_REQUIRED)
        payload = row.payload_json
        if space and row.object_type == "sealed.v1":
            fields = payload["fields"]
            if max_bytes is None and "codec" in fields:
                raise HTTPException(409, "空间含压缩密文，请升级 AIPP 后同步")
            if max_bytes is not None and len(fields["box"]) + 2048 > max_bytes:
                if changes:
                    has_more = True
                    break
                has_reference = True
                # The server never decrypts. Resolve the immutable change by seq on demand.
                fields = fields.copy()
                raw = base64.b64decode(fields.pop("box"), validate=True)
                fields["download"] = {"bytes": len(raw), "sha256": sha256(raw).hexdigest()}
                payload = {**payload, "fields": fields}
        change = PullChange(seq=row.seq, event_id=row.event_id, device_id=row.device_id,
                            object_type=row.object_type, object_id=row.object_id, operation=row.operation,
                            version=row.version, payload=payload, deleted_at=row.deleted_at,
                            created_at=row.created_at)
        if max_bytes is not None:
            size += len(change.model_dump_json().encode()) + 1
            if size > max_bytes:
                if not changes:
                    raise HTTPException(413, "单条记录超过分页预算")
                has_more = True
                break
        changes.append(change)
    rows.close()
    next_cursor = changes[-1].seq if changes else cursor
    db.commit()

    return PullResponse(
        cursor=next_cursor,
        has_more=has_more,
        changes=changes,
    )

