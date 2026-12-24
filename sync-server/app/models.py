from __future__ import annotations

from datetime import datetime

from sqlalchemy import BigInteger, DateTime, ForeignKey, Index, Integer, JSON, PrimaryKeyConstraint, String, UniqueConstraint
from sqlalchemy.orm import DeclarativeBase, Mapped, mapped_column


class Base(DeclarativeBase):
    pass


class Webhook(Base):
    __tablename__ = "webhook"
    __table_args__ = (UniqueConstraint("account_id", "assistant"),)
    id: Mapped[str] = mapped_column(String(36), primary_key=True)
    account_id: Mapped[str] = mapped_column(ForeignKey("sync_account.id", ondelete="CASCADE"))
    device: Mapped[str] = mapped_column(String(128))
    assistant: Mapped[str] = mapped_column(String(256))
    created_us: Mapped[int] = mapped_column(BigInteger, default=0, server_default="0")
    secret: Mapped[bytes]
    enabled: Mapped[bool] = mapped_column(default=True)


class WebhookUsage(Base):
    """No payload or FK to deletable hooks/spaces. Count receipts for the member."""
    __tablename__ = "webhook_usage"
    __table_args__ = (Index("ix_webhook_usage_member_time", "member", "created"),)
    id: Mapped[str] = mapped_column(String(36), primary_key=True)
    member: Mapped[str] = mapped_column(ForeignKey("member.email", ondelete="CASCADE"))
    hook: Mapped[str] = mapped_column(String(36))
    warning: Mapped[int] = mapped_column(Integer, default=0, server_default="0")
    created: Mapped[int] = mapped_column(BigInteger, index=True)


class WebhookEvent(Base):
    __tablename__ = "webhook_event"
    __table_args__ = (
        UniqueConstraint("hook", "delivery"),
        Index("ix_webhook_queue", "hook", "status", "created"),
    )
    id: Mapped[str] = mapped_column(String(36), primary_key=True)
    hook: Mapped[str] = mapped_column(ForeignKey("webhook.id", ondelete="CASCADE"))
    delivery: Mapped[str] = mapped_column(String(64))
    digest: Mapped[str] = mapped_column(String(64))
    queue_seq: Mapped[int] = mapped_column(BigInteger, index=True, server_default="0")
    created: Mapped[int] = mapped_column(BigInteger, index=True)
    status: Mapped[str] = mapped_column(String(24))
    payload: Mapped[bytes | None]


class UploadPart(Base):
    """Temporary ciphertext only. No change, quota debit or cursor until push commits."""
    __tablename__ = "sync_upload_part"
    account_id: Mapped[str] = mapped_column(ForeignKey("sync_account.id", ondelete="CASCADE"), primary_key=True)
    generation: Mapped[str] = mapped_column(String(36), primary_key=True)
    device_id: Mapped[str] = mapped_column(String(128), primary_key=True)
    digest: Mapped[str] = mapped_column(String(64), primary_key=True)
    offset: Mapped[int] = mapped_column(Integer, primary_key=True)
    total: Mapped[int] = mapped_column(Integer)
    data: Mapped[bytes]
    expires: Mapped[int] = mapped_column(BigInteger, index=True)


class SpaceTransition(Base):
    __tablename__ = "space_transition"
    account_id: Mapped[str] = mapped_column(ForeignKey("sync_account.id"), primary_key=True)
    generation: Mapped[str] = mapped_column(String(36), unique=True)
    proof: Mapped[str] = mapped_column(String(64))
    token_id: Mapped[str] = mapped_column(String(64))
    expires: Mapped[int] = mapped_column(BigInteger)
    total: Mapped[int] = mapped_column(BigInteger)
    done: Mapped[int] = mapped_column(BigInteger, default=0)
    cursor: Mapped[int] = mapped_column(BigInteger, default=0)
    receipt: Mapped[str | None] = mapped_column(String(64))


class StagedObject(Base):
    __tablename__ = "space_staging"
    __table_args__ = (UniqueConstraint("account_id", "object_id"), UniqueConstraint("account_id", "event_id"))
    account_id: Mapped[str] = mapped_column(ForeignKey("space_transition.account_id", ondelete="CASCADE"), primary_key=True)
    seq: Mapped[int] = mapped_column(BigInteger, primary_key=True)
    event_id: Mapped[str] = mapped_column(String(128))
    object_id: Mapped[str] = mapped_column(String(64))
    version: Mapped[int] = mapped_column(BigInteger)
    payload_json: Mapped[dict] = mapped_column(JSON)
    payload_hash: Mapped[str] = mapped_column(String(64))
    size: Mapped[int] = mapped_column(BigInteger)
    deleted_at: Mapped[datetime | None] = mapped_column(DateTime(timezone=True))
    created_at: Mapped[datetime] = mapped_column(DateTime(timezone=True))
    device_id: Mapped[str] = mapped_column(String(128))


class FormerGeneration(Base):
    __tablename__ = "former_generation"
    generation: Mapped[str] = mapped_column(String(36), primary_key=True)
    account_id: Mapped[str] = mapped_column(ForeignKey("sync_account.id"), index=True)


class Space(Base):
    __tablename__ = "encrypted_space"
    account_id: Mapped[str] = mapped_column(ForeignKey("sync_account.id"), primary_key=True)
    generation: Mapped[str] = mapped_column(String(36), unique=True)
    proof: Mapped[str | None] = mapped_column(String(128))
    used: Mapped[int] = mapped_column(BigInteger, default=0)


class ArchivedSpace(Base):
    __tablename__ = "archived_space"
    account_id: Mapped[str] = mapped_column(ForeignKey("sync_account.id"), primary_key=True)
    email: Mapped[str] = mapped_column(ForeignKey("member.email"), index=True)
    archived: Mapped[int] = mapped_column(BigInteger)


class Member(Base):
    __tablename__ = "member"
    email: Mapped[str] = mapped_column(String(254), primary_key=True)
    account_id: Mapped[str] = mapped_column(ForeignKey("sync_account.id"), unique=True)
    password: Mapped[str] = mapped_column(String(256))
    enabled: Mapped[bool] = mapped_column(default=True)
    expires: Mapped[int] = mapped_column(BigInteger, default=0)  # -1 permanent
    created: Mapped[int] = mapped_column(BigInteger)


class Ticket(Base):
    __tablename__ = "member_ticket"
    digest: Mapped[str] = mapped_column(String(64), primary_key=True)
    email: Mapped[str] = mapped_column(String(254), index=True)
    purpose: Mapped[str] = mapped_column(String(16))
    expires: Mapped[int] = mapped_column(BigInteger, index=True)
    data: Mapped[dict] = mapped_column(JSON)


class DeviceSession(Base):
    __tablename__ = "member_device_session"
    token_id: Mapped[str] = mapped_column(ForeignKey("sync_token.id"), primary_key=True)
    device_id: Mapped[str] = mapped_column(String(128))
    refresh_hash: Mapped[str] = mapped_column(String(64), unique=True)
    expires: Mapped[int] = mapped_column(BigInteger)


class MemberAudit(Base):
    __tablename__ = "member_audit"
    id: Mapped[int] = mapped_column(primary_key=True)
    created: Mapped[int] = mapped_column(BigInteger)
    actor: Mapped[str] = mapped_column(String(128))
    email: Mapped[str] = mapped_column(String(254))
    action: Mapped[str] = mapped_column(String(64))
    detail: Mapped[dict] = mapped_column(JSON)


class SyncAccount(Base):
    __tablename__ = "sync_account"

    id: Mapped[str] = mapped_column(String(64), primary_key=True)
    created_at: Mapped[datetime] = mapped_column(DateTime(timezone=True), nullable=False)


class ProactiveOwner(Base):
    __tablename__ = "proactive_owner"

    account_id: Mapped[str] = mapped_column(String(64), ForeignKey("sync_account.id", ondelete="CASCADE"), primary_key=True)
    device_id: Mapped[str] = mapped_column(String(128), nullable=False)


class SyncToken(Base):
    __tablename__ = "sync_token"

    id: Mapped[str] = mapped_column(String(64), primary_key=True)
    account_id: Mapped[str] = mapped_column(
        String(64), ForeignKey("sync_account.id", ondelete="CASCADE"), nullable=False
    )
    name: Mapped[str] = mapped_column(String(128), nullable=False)
    token_hash: Mapped[str] = mapped_column(String(64), unique=True, nullable=False)
    created_at: Mapped[datetime] = mapped_column(DateTime(timezone=True), nullable=False)
    revoked_at: Mapped[datetime | None] = mapped_column(DateTime(timezone=True), nullable=True)
    # None 表示永不过期；默认按 Settings.token_ttl_days 在创建时赋值
    expires_at: Mapped[datetime | None] = mapped_column(DateTime(timezone=True), nullable=True)


class SyncDevice(Base):
    __tablename__ = "sync_device"
    __table_args__ = (PrimaryKeyConstraint("account_id", "id", name="pk_sync_device"),)

    # One installation can join multiple sync spaces without changing its ID.
    id: Mapped[str] = mapped_column(String(128), nullable=False)
    account_id: Mapped[str] = mapped_column(
        String(64), ForeignKey("sync_account.id", ondelete="CASCADE"), nullable=False
    )
    name: Mapped[str] = mapped_column(String(256), nullable=False)
    created_at: Mapped[datetime] = mapped_column(DateTime(timezone=True), nullable=False)
    last_seen_at: Mapped[datetime | None] = mapped_column(DateTime(timezone=True), nullable=True)
    revoked_at: Mapped[datetime | None] = mapped_column(DateTime(timezone=True), nullable=True)


class SyncObject(Base):
    __tablename__ = "sync_object"

    account_id: Mapped[str] = mapped_column(
        String(64), ForeignKey("sync_account.id", ondelete="CASCADE"), primary_key=True
    )
    object_type: Mapped[str] = mapped_column(String(128), primary_key=True)
    object_id: Mapped[str] = mapped_column(String(128), primary_key=True)
    version: Mapped[int] = mapped_column(Integer, nullable=False)
    payload_json: Mapped[dict | None] = mapped_column(JSON, nullable=True)
    payload_hash: Mapped[str] = mapped_column(String(64), nullable=False)
    deleted_at: Mapped[datetime | None] = mapped_column(DateTime(timezone=True), nullable=True)
    updated_at: Mapped[datetime] = mapped_column(DateTime(timezone=True), nullable=False)
    updated_by_device_id: Mapped[str] = mapped_column(String(128), nullable=False)


class SyncChange(Base):
    __tablename__ = "sync_change"
    __table_args__ = (
        UniqueConstraint("account_id", "event_id", name="uq_sync_change_account_event"),
        UniqueConstraint(
            "account_id",
            "object_type",
            "object_id",
            "version",
            name="uq_sync_change_account_object_version",
        ),
        Index("idx_sync_change_account_seq", "account_id", "seq"),
    )

    seq: Mapped[int] = mapped_column(Integer, primary_key=True, autoincrement=True)
    account_id: Mapped[str] = mapped_column(
        String(64), ForeignKey("sync_account.id", ondelete="CASCADE"), nullable=False
    )
    event_id: Mapped[str] = mapped_column(String(128), nullable=False)
    object_type: Mapped[str] = mapped_column(String(128), nullable=False)
    object_id: Mapped[str] = mapped_column(String(128), nullable=False)
    operation: Mapped[str] = mapped_column(String(16), nullable=False)
    version: Mapped[int] = mapped_column(Integer, nullable=False)
    payload_json: Mapped[dict | None] = mapped_column(JSON, nullable=True)
    deleted_at: Mapped[datetime | None] = mapped_column(DateTime(timezone=True), nullable=True)
    device_id: Mapped[str] = mapped_column(String(128), nullable=False)
    created_at: Mapped[datetime] = mapped_column(DateTime(timezone=True), nullable=False)


class VaultRefreshClaim(Base):
    __tablename__ = "vault_refresh_claim"
    account_id: Mapped[str] = mapped_column(String(64), ForeignKey("sync_account.id", ondelete="CASCADE"), primary_key=True)
    object_id: Mapped[str] = mapped_column(String(128), primary_key=True)
    version: Mapped[int] = mapped_column(Integer, primary_key=True)
    claim_id: Mapped[str] = mapped_column(String(128), nullable=False)
    device_id: Mapped[str] = mapped_column(String(128), nullable=False)
    created_at: Mapped[datetime] = mapped_column(DateTime(timezone=True), nullable=False)

