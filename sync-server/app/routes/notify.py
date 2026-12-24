"""One SSE stream per device, with independent sync and Webhook subscriptions."""
from __future__ import annotations

import asyncio
import json
import time
from collections.abc import AsyncIterator

from fastapi import APIRouter, Depends, HTTPException, Query, Request
from fastapi.responses import StreamingResponse
from sqlalchemy import select
from sqlalchemy.orm import Session
from starlette.concurrency import run_in_threadpool

from app.auth import AuthContext, ensure_device, require_auth, require_device_id
from app.config import Settings, get_settings
from app.db import get_db, get_sessionmaker
from app.models import SyncDevice, Webhook, WebhookEvent
from app.services.cursor import latest_cursor
from app.services.notify import NotifyHub, NotifyPayload
from app.services.webhook_quota import DAY

router = APIRouter(prefix="/v1/sync", tags=["sync"])


def get_notify_hub(request: Request) -> NotifyHub:
    return request.app.state.notify_hub


@router.get("/notify")
async def notify_stream(
    request: Request,
    cursor: int = Query(default=0, ge=0),
    continuous: bool = False,
    sync: bool = True,
    webhooks: bool = False,
    auth: AuthContext = Depends(require_auth),
    device_id: str = Depends(require_device_id),
    db: Session = Depends(get_db),
    hub: NotifyHub = Depends(get_notify_hub),
    settings: Settings = Depends(get_settings),
) -> StreamingResponse:
    if not sync and not webhooks:
        raise HTTPException(400, "请至少订阅一种通知")
    if webhooks and (not auth.device or auth.device != device_id or db.info.get("paused_device")):
        raise HTTPException(403, "当前设备不能订阅 Webhook")
    ensure_device(db, auth, device_id)
    deadline = db.info.get("auth_until")
    db.commit()
    db.close()

    def check_state(catch_up: bool):
        # Release the DB connection before waiting for a notification. No DB work on heartbeat.
        with get_sessionmaker()() as check:
            try:
                if require_auth(request, check, settings) != auth:
                    return None
            except HTTPException:
                return None
            device = check.get(SyncDevice, (auth.account_id, device_id))
            if not device or device.revoked_at or (webhooks and check.info.get("paused_device")):
                return None
            latest = latest_cursor(check, auth.account_id) if sync and catch_up else 0
            pending = webhooks and catch_up and check.scalar(select(WebhookEvent.id).join(Webhook).where(
                Webhook.account_id == auth.account_id, Webhook.device == device_id, Webhook.enabled.is_(True),
                WebhookEvent.status == "queued", WebhookEvent.created >= int(time.time()) - DAY).limit(1))
            return latest, pending

    async def event_gen() -> AsyncIterator[str]:
        # Subscribe first: concurrent commits are covered by the snapshot or a queued hint.
        queue = await hub.subscribe(auth.account_id)
        try:
            snapshot = await run_in_threadpool(check_state, True)
            if snapshot is None:
                return
            latest, pending = snapshot
            seen = cursor
            if continuous:
                yield f"event: ready\ndata: {settings.notify_heartbeat_seconds}\n\n"
            if pending:
                yield "event: webhook_ready\ndata: {}\n\n"
                if not continuous:
                    return
            if latest > seen:
                yield _sync_event(NotifyPayload(latest))
                seen = latest
                if not continuous:
                    return
            while True:
                timeout = settings.notify_heartbeat_seconds
                if deadline is not None:
                    timeout = min(timeout, deadline - time.time())
                    if timeout <= 0:
                        break
                try:
                    hint = await asyncio.wait_for(queue.get(), timeout=timeout)
                except TimeoutError:
                    if deadline is not None and time.time() >= deadline:
                        break
                    yield ": ping\n\n"
                    continue
                if hint.kind == "invalidate":
                    if hint.device_id is None or hint.device_id == device_id:
                        break
                    continue
                if hint.kind == "webhook_ready":
                    if not webhooks or hint.device_id != device_id:
                        continue
                elif not sync or hint.device_id == device_id or hint.cursor <= seen:
                    continue
                if await run_in_threadpool(check_state, False) is None:
                    break
                if hint.kind == "webhook_ready":
                    yield "event: webhook_ready\ndata: {}\n\n"
                else:
                    yield _sync_event(hint)
                    seen = hint.cursor
                if not continuous:
                    break
        finally:
            await hub.unsubscribe(auth.account_id, queue)

    return StreamingResponse(event_gen(), media_type="text/event-stream", headers={
        "Cache-Control": "no-cache", "Connection": "keep-alive", "X-Accel-Buffering": "no",
    })


def _sync_event(payload: NotifyPayload) -> str:
    data = json.dumps({"cursor": payload.cursor, "device_id": payload.device_id}, separators=(",", ":"))
    return f"event: sync\ndata: {data}\n\n"
