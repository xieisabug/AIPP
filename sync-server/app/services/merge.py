from __future__ import annotations

import base64
import json
import re
from datetime import UTC, datetime, timedelta
from hashlib import sha256
from uuid import uuid4

from sqlalchemy import select
from sqlalchemy.orm import Session

from app.config import Settings
from app.models import Member, Space, SyncChange, SyncObject, VaultRefreshClaim
from app.membership import archived_bytes, benefits
from app.schemas import AcceptedEvent, ConflictEvent, PushEvent, RejectedEvent
from app.services.conflict import should_accept_stale_event
from app.services.provider_settings import canonical_payload, repair_payload


def payload_to_dict(event: PushEvent) -> dict | None:
    if event.payload is None:
        return None
    return event.payload.model_dump(mode="json")


def payload_hash(payload: dict | None, deleted_at: datetime | None = None) -> str:
    material = {"payload": payload, "deleted_at": deleted_at.isoformat() if deleted_at else None}
    encoded = json.dumps(material, sort_keys=True, separators=(",", ":"), ensure_ascii=False)
    return sha256(encoded.encode("utf-8")).hexdigest()


def payload_size(payload: dict | None) -> int:
    if payload is None:
        return 0
    return len(json.dumps(payload, ensure_ascii=False, separators=(",", ":")).encode("utf-8"))


def replay_existing_change(existing: SyncChange, event: PushEvent) -> AcceptedEvent | RejectedEvent:
    """Use identical idempotency checks for normal retries and uniqueness races."""
    payload = None if event.operation == "delete" and event.object_type != "sealed.v1" else payload_to_dict(event)
    # Old history retains its exact request. New history stores the canonical form.
    if existing.payload_json != payload:
        try:
            payload = canonical_payload(event.object_type, payload)
        except ValueError:
            return RejectedEvent(event_id=event.event_id, reason="event_id_conflict")
    if (
        existing.object_type != event.object_type
        or existing.object_id != event.object_id
        or existing.operation != event.operation
        or existing.payload_json != payload
    ):
        return RejectedEvent(event_id=event.event_id, reason="event_id_conflict")
    return AcceptedEvent(
        event_id=event.event_id,
        object_type=existing.object_type,
        object_id=existing.object_id,
        server_version=existing.version,
        server_seq=existing.seq,
    )


def sealed_size(payload: dict) -> int:
    return len(base64.b64decode(payload["fields"]["box"], validate=True))


def valid_envelope(event: PushEvent, payload: dict | None) -> bool:
    if not payload or set(payload) != {"fields", "refs"} or payload["refs"]:
        return False
    fields = payload["fields"]
    if set(fields) != {"box", "event"} and not (
        set(fields) == {"box", "event", "codec"} and fields["codec"] == "zlib1" and event.operation == "upsert"
    ):
        return False
    if fields["event"] != event.event_id:
        return False
    if not re.fullmatch("[0-9a-f]{64}", event.object_id) or not isinstance(fields["box"], str):
        return False
    try:
        size = sealed_size(payload)
        return size >= 29 and (event.operation != "delete" or size <= 4096)
    except ValueError:
        return False


def process_push_event(
    db: Session,
    settings: Settings,
    account_id: str,
    device_id: str,
    event: PushEvent,
) -> AcceptedEvent | ConflictEvent | RejectedEvent:
    if not settings.min_client_schema_version <= event.client_schema_version <= settings.max_client_schema_version:
        return RejectedEvent(event_id=event.event_id, reason="schema_version_unsupported")
    if event.object_schema_version != 1:
        return RejectedEvent(event_id=event.event_id, reason="object_schema_version_unsupported")

    payload = payload_to_dict(event)
    # Legacy schema repair (migration 0006) runs before encrypted_space exists.
    space = db.get(Space, account_id) if event.object_type == "sealed.v1" else None
    if space is not None:
        if not space.proof or event.object_type != "sealed.v1" or not valid_envelope(event, payload):
            return RejectedEvent(event_id=event.event_id, reason="encrypted_payload_required")
    elif event.object_type == "sealed.v1":
        return RejectedEvent(event_id=event.event_id, reason="space_not_initialized")
    if settings.max_payload_bytes > 0 and payload_size(payload) > settings.max_payload_bytes:
        return RejectedEvent(event_id=event.event_id, reason="payload_too_large")

    if event.object_type == "mcp.vault_secret" and event.operation == "upsert":
        value = (payload or {}).get("fields", {}).get("value")
        if not isinstance(value, dict) or value.get("alg") != "aipp-e2e-aes256gcm-v1" or not all(
            isinstance(value.get(name), str) and value[name] for name in ("kid", "nonce", "ct")
        ):
            return RejectedEvent(event_id=event.event_id, reason="vault_ciphertext_required")

    existing_change = db.scalar(
        select(SyncChange).where(
            SyncChange.account_id == account_id,
            SyncChange.event_id == event.event_id,
        )
    )
    if existing_change is not None:
        # Idempotent replay must describe the same write; a reused event_id with
        # different content means a client bug and must not be acknowledged.
        return replay_existing_change(existing_change, event)

    if event.object_type in {"llm.provider_secret", "mcp.vault_secret"} and event.operation == "upsert":
        configs = db.scalars(select(SyncObject).where(
            SyncObject.account_id == account_id, SyncObject.object_type == "system.feature_config",
            SyncObject.deleted_at.is_(None),
        ).with_for_update()).all()
        for config in configs:
            fields = (config.payload_json or {}).get("fields", {})
            if fields.get("feature_code") == "data_sync_secret" and fields.get("key") == "key_check":
                try:
                    check = json.loads(fields["value"])["check"]
                    kid = (payload or {})["fields"]["value"]["kid"]
                except (KeyError, TypeError, ValueError):
                    return RejectedEvent(event_id=event.event_id, reason="secret_key_epoch_invalid")
                if kid != check[:12]:
                    return RejectedEvent(event_id=event.event_id, reason="secret_key_epoch_mismatch")

    current = db.get(SyncObject, (account_id, event.object_type, event.object_id), with_for_update=True)
    fields = (payload or {}).get("fields", {})
    if event.object_type == "system.feature_config" and fields.get("feature_code") == "data_sync_secret" and fields.get("key") == "key_check":
        old_value = (current.payload_json or {}).get("fields", {}).get("value") if current else None
        if fields.get("value") != old_value:
            active_claim = db.scalar(select(VaultRefreshClaim).join(SyncObject,
                (SyncObject.account_id == VaultRefreshClaim.account_id)
                & (SyncObject.object_id == VaultRefreshClaim.object_id)
                & (SyncObject.version == VaultRefreshClaim.version)
                & (SyncObject.object_type == "mcp.vault_secret")
            ).where(VaultRefreshClaim.account_id == account_id, SyncObject.deleted_at.is_(None)).limit(1))
            if active_claim is not None:
                return RejectedEvent(event_id=event.event_id, reason="vault_refresh_in_progress: finish refresh or reconnect before rotating keys")

    if space and (event.base_version or 0) > (current.version if current else 0):
        return RejectedEvent(event_id=event.event_id, reason="invalid_base_version")
    if not should_accept_stale_event(event, current, set() if space else set(settings.stale_lww_types)):
        assert current is not None
        repair_provider_setting(db, settings, current)
        return ConflictEvent(
            event_id=event.event_id,
            object_type=event.object_type,
            object_id=event.object_id,
            server_version=current.version,
            server_payload=current.payload_json,
            server_operation="delete" if current.deleted_at is not None else "upsert",
        )

    now = datetime.now(UTC)
    version = (current.version + 1) if current is not None else 1
    deleted_at = now if event.operation == "delete" else None
    stored_payload = None if event.operation == "delete" and not space else payload
    if space:
        old = sealed_size(current.payload_json) if current and not current.deleted_at else 0
        delta = (0 if deleted_at else sealed_size(payload)) - old
        user = db.scalar(select(Member).where(Member.account_id == account_id))
        if user and delta > 0:
            used = space.used + archived_bytes(db, user.email)
            if used + delta > benefits(user, settings)[0]:
                return RejectedEvent(event_id=event.event_id, reason="云端容量不足，变更保留在本机")
        if current and current.version >= 60:
            oldest = db.scalar(select(SyncChange.created_at).where(
                SyncChange.account_id == account_id, SyncChange.object_type == event.object_type,
                SyncChange.object_id == event.object_id, SyncChange.version == current.version - 59))
            if oldest and oldest.replace(tzinfo=UTC) > now - timedelta(minutes=1):
                return RejectedEvent(event_id=event.event_id, reason="该对象更新过于频繁，请稍后重试")
        space.used += delta
    try:
        stored_payload = canonical_payload(event.object_type, stored_payload)
    except ValueError as error:
        return RejectedEvent(event_id=event.event_id, reason=str(error))
    stored_hash = payload_hash(stored_payload, deleted_at)

    if current is None:
        current = SyncObject(
            account_id=account_id,
            object_type=event.object_type,
            object_id=event.object_id,
            version=version,
            payload_json=stored_payload,
            payload_hash=stored_hash,
            deleted_at=deleted_at,
            updated_at=now,
            updated_by_device_id=device_id,
        )
        db.add(current)
    else:
        current.version = version
        current.payload_json = stored_payload
        current.payload_hash = stored_hash
        current.deleted_at = deleted_at
        current.updated_at = now
        current.updated_by_device_id = device_id

    change = SyncChange(
        account_id=account_id,
        event_id=event.event_id,
        object_type=event.object_type,
        object_id=event.object_id,
        operation=event.operation,
        version=version,
        payload_json=stored_payload,
        deleted_at=deleted_at,
        device_id=device_id,
        created_at=now,
    )
    db.add(change)
    db.flush()

    return AcceptedEvent(
        event_id=event.event_id,
        object_type=event.object_type,
        object_id=event.object_id,
        server_version=version,
        server_seq=change.seq,
    )

def repair_provider_setting(db: Session, settings: Settings, current: SyncObject) -> bool:
    """Publish a repair as a new version so caught-up clients also receive it."""
    if current.deleted_at is not None or current.object_type not in {"system.feature_config", "assistant.model_config"}:
        return False
    repaired = repair_payload(db, current)
    if repaired is None or repaired == current.payload_json:
        return False
    event = PushEvent(event_id=str(uuid4()), object_type=current.object_type, object_id=current.object_id,
                      operation="upsert", base_version=current.version, payload=repaired,
                      client_schema_version=settings.max_client_schema_version)
    result = process_push_event(db, settings, current.account_id, "server-provider-migration", event)
    if not isinstance(result, AcceptedEvent):
        raise RuntimeError(f"provider reference repair failed for {current.object_id}: {result}")
    return True
