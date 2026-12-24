from __future__ import annotations

import asyncio
import logging
from contextlib import asynccontextmanager

from fastapi import FastAPI, Request
from fastapi.responses import JSONResponse

from app.config import Settings, get_settings
from app.db import configure_database, get_sessionmaker, init_db
from app.member_admin import compact
from app.routes import admin, inspect, member, notify, proactive, pull, push, space, status, vault
from app.services.notify import NotifyHub
from app.routes import chunks, transition, webhooks


def compact_batch():
    with get_sessionmaker()() as db:
        webhooks.expire(db)
        db.commit()
        return compact(db)


async def retire_changes():
    while True:
        try:
            while await asyncio.to_thread(compact_batch) == 5000:
                await asyncio.sleep(1)
        except Exception:
            logging.exception("Encrypted space retention failed")
        await asyncio.sleep(6 * 3600)


def create_app(settings: Settings | None = None) -> FastAPI:
    settings = settings or get_settings()
    settings.validate_bootstrap_security()
    configure_database(settings)
    init_db(settings)

    @asynccontextmanager
    async def lifespan(app: FastAPI):
        app.state.notify_hub.bind_loop(asyncio.get_running_loop())
        # In-memory SQLite shares a single DBAPI connection. A concurrent
        # maintenance commit could commit/rollback an active test request.
        in_memory = settings.database_url in ("sqlite://", "sqlite:///:memory:")
        cleanup = None if in_memory else asyncio.create_task(retire_changes())
        try:
            yield
        finally:
            if cleanup is not None:
                cleanup.cancel()
                await asyncio.gather(cleanup, return_exceptions=True)

    app = FastAPI(title="AIPP Sync Server", version="0.1.0", lifespan=lifespan)
    app.dependency_overrides[get_settings] = lambda: settings
    app.state.settings = settings
    app.state.notify_hub = NotifyHub()
    get_sessionmaker().configure(info={"notify_hub": app.state.notify_hub})

    max_body = settings.max_request_body_bytes

    @app.middleware("http")
    async def limit_request_body(request: Request, call_next):
        # 基于 Content-Length 的提前拒绝；chunked 传输无此头时放行，
        # 由事件级校验（max_events_per_push / payload 校验）兜底。
        if max_body > 0:
            content_length = request.headers.get("content-length")
            if content_length is not None and content_length.isdigit() and int(content_length) > max_body:
                return JSONResponse(status_code=413, content={"detail": "request body too large"})
        if settings.members:
            if request.method in ("POST", "PUT", "PATCH") and not request.headers.get("content-length", "").isdigit():
                return JSONResponse(status_code=411, content={"detail": "content length required"})
            if request.url.path.startswith("/member") and int(request.headers.get("content-length", "0")) > 8192:
                return JSONResponse(status_code=413, content={"detail": "request body too large"})
        response = await call_next(request)
        if settings.members:
            response.headers["Cache-Control"] = "no-store"
            response.headers["Referrer-Policy"] = "no-referrer"
            response.headers["X-Content-Type-Options"] = "nosniff"
            response.headers["Content-Security-Policy"] = (
                "default-src 'self'; frame-ancestors 'none'; form-action 'self'; base-uri 'none'; object-src 'none'"
            )
        return response

    @app.get("/health")
    def health() -> dict[str, str]:
        return {"status": "ok"}

    app.include_router(status.router)
    app.include_router(inspect.router)
    app.include_router(push.router)
    app.include_router(chunks.router)
    app.include_router(pull.router)
    app.include_router(proactive.router)
    app.include_router(notify.router)
    app.include_router(space.router)
    app.include_router(transition.router)
    if settings.members:
        app.add_api_route("/", member.page, methods=["GET", "HEAD"], include_in_schema=False)
        app.include_router(member.router)
        app.state.hook_cipher = webhooks.cipher(settings)
        app.include_router(webhooks.router)
    else:
        app.include_router(admin.router)
    app.include_router(vault.router)
    return app
