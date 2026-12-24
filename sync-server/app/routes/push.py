from __future__ import annotations

import logging

from fastapi import APIRouter, Depends, HTTPException, Request, status
from pydantic import ValidationError
from sqlalchemy import select
from sqlalchemy.exc import IntegrityError
from sqlalchemy.orm import Session

from app.auth import AuthContext, ensure_device, require_auth
from app.config import Settings, get_settings
from app.db import get_db
from app.models import Space, SyncChange, SyncObject, SyncToken
from app.membership import lock_account
from app.routes.transition import check_writable
from app.routes.chunks import assemble
from app.schemas import AcceptedEvent, ConflictEvent, PushEvent, PushRequest, PushResponse, RejectedEvent
from app.services.merge import process_push_event, replay_existing_change
from app.services.notify import NotifyHub
from app.services.provider_settings import CAPABILITY_HEADER, UPGRADE_REQUIRED, requires_ref_reader

logger = logging.getLogger(__name__)

router = APIRouter(prefix="/v1/sync", tags=["sync"])


def recover_from_integrity_error(
    db: Session, account_id: str, event
) -> AcceptedEvent | ConflictEvent | RejectedEvent:
    """Map a unique-constraint violation to the correct sync semantics.

    - Duplicate event_id (concurrent retry): replay the stored accepted result.
    - Duplicate (object_type, object_id, version): a concurrent push won the
      version race; report a conflict so the client re-bases.
    """
    existing_change = db.scalar(
        select(SyncChange).where(
            SyncChange.account_id == account_id,
            SyncChange.event_id == event.event_id,
        )
    )
    if existing_change is not None:
        return replay_existing_change(existing_change, event)
    current = db.get(SyncObject, (account_id, event.object_type, event.object_id))
    if current is not None:
        return ConflictEvent(
            event_id=event.event_id,
            object_type=event.object_type,
            object_id=event.object_id,
            server_version=current.version,
            server_payload=current.payload_json,
            server_operation="delete" if current.deleted_at is not None else "upsert",
        )
    return RejectedEvent(event_id=event.event_id, reason="integrity_error")


@router.post("/push", response_model=PushResponse)
def push_events(
    request: PushRequest,
    http_request: Request,
    auth: AuthContext = Depends(require_auth),
    db: Session = Depends(get_db),
    settings: Settings = Depends(get_settings),
) -> PushResponse:
    if len(request.events) > settings.max_events_per_push:
        raise HTTPException(status_code=status.HTTP_413_REQUEST_ENTITY_TOO_LARGE, detail="too many events")

    lock_account(db, auth.account_id)
    check_writable(db, auth.account_id)
    # Serialize initialization, revocation and quota accounting with writes.
    token = db.get(SyncToken, auth.token_id, populate_existing=True)
    if not token or token.revoked_at:
        raise HTTPException(401, "设备已移除")
    space = db.get(Space, auth.account_id)
    if settings.members and space is None:
        raise HTTPException(403, "会员空间不可用")
    if space and (not space.proof or http_request.headers.get("X-AIPP-Space") != space.generation):
        raise HTTPException(409, "请使用支持全量加密的新客户端并解锁当前空间")
    ensure_device(db, auth, request.device_id, request.device_name)

    accepted: list[AcceptedEvent] = []
    conflicts: list[ConflictEvent] = []
    rejected: list[RejectedEvent] = []

    incoming = request.events
    if space:
        references = sum(
            isinstance(e, dict) and isinstance(e.get("payload"), dict)
            and isinstance(e["payload"].get("fields"), dict) and "upload" in e["payload"]["fields"]
            for e in incoming
        )
        if references and len(incoming) != 1:
            raise HTTPException(413, "分块对象须单独提交")
        incoming = sorted(incoming, key=lambda item: not (isinstance(item, dict) and item.get("operation") == "delete"))
    for raw_event in incoming:
        try:
            event = PushEvent.model_validate(raw_event)
        except ValidationError as error:
            raw_id = raw_event.get("event_id") if isinstance(raw_event, dict) else None
            event_id = raw_id if isinstance(raw_id, str) else ""
            rejected.append(RejectedEvent(event_id=event_id, reason=f"invalid_event: {error}"))
            continue
        if space and event.object_type != "sealed.v1":
            rejected.append(RejectedEvent(event_id=event.event_id, reason="encrypted_payload_required"))
            continue
        if space:
            assemble(db, space, request.device_id, event)
        # A bad event or concurrent duplicate must not roll back the entire batch.
        try:
            with db.begin_nested():
                result = process_push_event(db, settings, auth.account_id, request.device_id, event)
        except IntegrityError:
            result = recover_from_integrity_error(db, auth.account_id, event)
        except Exception:
            logger.exception("failed to process push event %s", event.event_id)
            result = RejectedEvent(event_id=event.event_id, reason="internal_error")
        if isinstance(result, AcceptedEvent):
            accepted.append(result)
        elif isinstance(result, ConflictEvent):
            if http_request.headers.get(CAPABILITY_HEADER) != "1" and requires_ref_reader(result.object_type, result.server_payload):
                rejected.append(RejectedEvent(event_id=result.event_id, reason=UPGRADE_REQUIRED))
            else:
                conflicts.append(result)
        else:
            rejected.append(result)

    db.commit()
    if accepted:
        # Notify other devices subscribed via SSE so they pull without waiting for poll.
        hub: NotifyHub = http_request.app.state.notify_hub
        hub.publish_threadsafe(
            auth.account_id,
            max(item.server_seq for item in accepted),
            request.device_id,
        )
    return PushResponse(accepted=accepted, conflicts=conflicts, rejected=rejected)

