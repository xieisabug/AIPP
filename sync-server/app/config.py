from __future__ import annotations

from functools import lru_cache
from pathlib import Path

from pydantic import Field
from pydantic_settings import BaseSettings, SettingsConfigDict


class Settings(BaseSettings):
    model_config = SettingsConfigDict(env_prefix="AIPP_SYNC_", env_file=".env", extra="ignore")

    database_url: str = "sqlite:///./data/aipp-sync.db"
    base_url: str = "http://localhost:8080"
    bootstrap_account_id: str = "default"
    bootstrap_token: str | None = None
    members: bool = False
    webhook_key: str | None = Field(default=None, repr=False)
    public_registration: bool = False
    resend_key: str | None = None
    mail_from: str | None = None
    free_bytes: int = Field(default=1_000_000_000, gt=0)
    member_bytes: int = Field(default=20_000_000_000, gt=0)
    free_devices: int = Field(default=3, gt=0)
    notify_heartbeat_seconds: int = Field(default=60, ge=5, le=300)
    free_webhook_hooks: int = Field(default=3, gt=0)
    member_webhook_hooks: int = Field(default=20, gt=0)
    free_webhook_monthly: int = Field(default=1000, gt=0)
    member_webhook_monthly: int = Field(default=20000, gt=0)
    free_webhook_minute: int = Field(default=15, gt=0)
    member_webhook_minute: int = Field(default=60, gt=0)
    free_webhook_pending: int = Field(default=30, gt=0)
    member_webhook_pending: int = Field(default=200, gt=0)
    free_webhook_bytes: int = Field(default=262144, gt=0)
    member_webhook_bytes: int = Field(default=1048576, gt=0)

    @property
    def email_ready(self) -> bool:
        return bool(self.resend_key and self.mail_from)
    min_client_schema_version: int = 1
    max_client_schema_version: int = 2
    max_events_per_push: int = Field(default=500, ge=1, le=5000)
    # 0 means unlimited. Self-hosted sync must not reject large conversations by default.
    max_payload_bytes: int = Field(default=0, ge=0)
    # HTTP 请求体大小上限（字节），默认 64MB（大对话/附件同步）；0 表示不限制。
    # 客户端还会按体积分批，避免撞上限；前面若有反向代理请同步调大 body 限制。
    max_request_body_bytes: int = Field(default=64 * 1024 * 1024, ge=0)
    # token 有效期（天），默认 1 年；0 表示永不过期
    token_ttl_days: int = Field(default=365, ge=0)
    # Object types whose stale writes are accepted in server receive order (last-write-wins).
    # Empty by default: every other stale write is reported as a conflict.
    stale_lww_types: list[str] = Field(default_factory=list)

    def is_local_base_url(self) -> bool:
        host = self.base_url.split("://", 1)[-1].split("/", 1)[0].split(":", 1)[0].lower()
        return host in {"localhost", "127.0.0.1", "::1", "[::1]"}

    def validate_bootstrap_security(self) -> None:
        """Refuse to start with a missing/known-default token on a non-local deployment."""
        token = (self.bootstrap_token or "").strip()
        if self.members:
            if token:
                raise RuntimeError("Member service must use a separate database without a bootstrap token")
            if not self.base_url.startswith("https://") and self.base_url.split(":")[:2] not in (
                ["http", "//127.0.0.1"], ["http", "//localhost"]
            ):
                raise RuntimeError("Member service requires HTTPS or a loopback origin")
            if self.public_registration and (not self.email_ready or not self.base_url.startswith("https://")):
                raise RuntimeError("Configure HTTPS and email before opening registration")
            return
        if self.is_local_base_url():
            if not token:
                print(
                    "[AIPP Sync] WARNING: AIPP_SYNC_BOOTSTRAP_TOKEN is not set; "
                    "no bootstrap token will be created. Set it before exposing this service."
                )
            return
        if not token or token == "dev-token":
            raise RuntimeError(
                "AIPP_SYNC_BOOTSTRAP_TOKEN must be set to a private token when base_url is not localhost; "
                "the public default 'dev-token' is not allowed."
            )

    def ensure_sqlite_parent(self) -> None:
        if not self.database_url.startswith("sqlite:///"):
            return
        raw_path = self.database_url.removeprefix("sqlite:///")
        if raw_path == ":memory:":
            return
        Path(raw_path).parent.mkdir(parents=True, exist_ok=True)


@lru_cache
def get_settings() -> Settings:
    return Settings()
