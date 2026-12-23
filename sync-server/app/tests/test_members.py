import base64
import hashlib
from datetime import UTC, datetime, timedelta

import pytest
from fastapi.testclient import TestClient
from sqlalchemy import select, update

from app import membership
from app.config import Settings
from app.db import get_sessionmaker
from app.factory import create_app
from app.member_admin import compact, manage
from app.models import SyncChange, Member
from app.routes import member
from app.tests.test_sync_api import make_client, auth_headers, sample_event

ORIGIN = "http://127.0.0.1:18080"
BROWSER = {"Origin": ORIGIN}
VERIFIER = "B" * 43
CHALLENGE = base64.urlsafe_b64encode(hashlib.sha256(VERIFIER.encode()).digest()).decode().rstrip("=")


@pytest.fixture
def client():
    member._windows.clear()
    settings = Settings(_env_file=None, database_url="sqlite:///:memory:", members=True,
                        base_url=ORIGIN, free_devices=1, free_bytes=60)
    with TestClient(create_app(settings), base_url=ORIGIN) as web:
        yield web


def test_member_home_is_the_login_page_only_on_member_servers():
    assert make_client().get("/").status_code == 404
    origin = "https://sync.example.org"
    settings = Settings(_env_file=None, database_url="sqlite:///:memory:", members=True,
                        base_url=origin)
    with TestClient(create_app(settings), base_url=origin) as web:
        home = web.get("/")
        assert home.status_code == 200 and home.content == web.get("/member").content
        assert home.headers["cache-control"] == "no-store"
        assert web.get("/member/brand.png").headers["content-type"] == "image/png"
        assert web.head("/").status_code == 200
        assert web.get("/member/config").json() == {"registration": False, "mail": False}
        with get_sessionmaker()() as db:
            code = membership.issue(db, "owner@example.org", "invite", 600)
            db.commit()
        data = dict(email="owner@example.org", password="test-password", action="invite", code=code)
        assert web.post("/member/login", json=data, headers=BROWSER).status_code == 403
        accepted = web.post("/member/login", json=data, headers={"Origin": origin})
        assert accepted.status_code == 200
        assert "Secure" in accepted.headers["set-cookie"]


def enroll(client, email="test@example.org"):
    with get_sessionmaker()() as db:
        invite = membership.issue(db, email, "invite", 600)
        db.commit()
    data = dict(email=email, password="sample-password", code=invite, action="invite")
    assert client.post("/member/login", json=data).status_code == 403
    assert client.post("/member/login", json=data, headers=BROWSER).status_code == 200
    assert client.post("/member/login", json=data, headers=BROWSER).status_code == 401


def grant(client, device="A"):
    return client.post("/member/authorize", headers=BROWSER,
                       json=dict(device=device, name="Desktop", challenge=CHALLENGE))


def exchange(client):
    code = grant(client).json()["code"]
    data = dict(code=code, verifier=VERIFIER)
    assert client.post("/member/exchange", json=dict(code=code, verifier="A"*43)).status_code == 401
    session = client.post("/member/exchange", json=data).json()
    assert client.post("/member/exchange", json=data).status_code == 401
    return session


def test_member_login_device_rotation_and_revocation(client):
    assert client.get("/member").status_code == 200
    assert client.get("/member/config").json() == {"registration": False, "mail": False}
    enroll(client)
    session = exchange(client)
    h = auth_headers(session["access"], "A")
    assert grant(client, "B").status_code == 409
    assert client.get("/v1/admin/tokens", headers=h).status_code == 404
    assert client.get("/v1/space", headers=h).json()["capacity"] == 60
    new = client.post("/member/refresh", json={"refresh": session["refresh"]}).json()
    assert client.post("/member/refresh", json={"refresh": session["refresh"]}).status_code == 401
    assert client.get("/v1/space", headers=h).status_code == 401
    assert client.post("/member/remove", headers=BROWSER, json={"device":"A"}).is_success
    assert client.get("/v1/space", headers=auth_headers(new["access"])).status_code == 401
    assert client.post("/member/refresh", json={"refresh": new["refresh"]}).status_code == 401


def test_revoked_member_stream_drops_queued_device_notification(client, monkeypatch):
    from app.services.notify import NotifyHub, NotifyPayload

    enroll(client)
    session = exchange(client)
    original = NotifyHub.subscribe

    async def revoke_after_subscribe(hub, account_id):
        queue = await original(hub, account_id)
        with get_sessionmaker()() as db:
            membership.revoke(db, account_id, "A")
            db.commit()
        queue.put_nowait(NotifyPayload(42, "other-device"))
        return queue

    monkeypatch.setattr(NotifyHub, "subscribe", revoke_after_subscribe)
    result = client.get("/v1/sync/notify", headers=auth_headers(session["access"], "A"))
    assert result.is_success and not result.content


def event(n, size=40, obj="a", version=0, op="upsert"):
    payload = {"fields":{"event":str(n),"box":base64.b64encode(b"x"*size).decode()},"refs":{}}
    return dict(event_id=str(n), object_type="sealed.v1", object_id=obj * 64, operation=op,
                base_version=version, payload=payload)


def test_encrypted_space_quota_retention_and_isolation(client):
    enroll(client)
    session = exchange(client)
    h = auth_headers(session["access"], "A")
    info = client.get("/v1/space", headers=h).json()
    init = {"generation":info["generation"],"proof":"a"*64}
    assert client.post("/v1/space", json=init, headers=h).is_success
    assert client.post("/v1/space", json=init | {"proof":"b"*64}, headers=h).status_code == 409
    assert client.get("/v1/sync/pull", headers=h).status_code == 409
    h["X-AIPP-Space"] = info["generation"]
    assert client.get("/v1/sync/pull", headers=h | {"X-AIPP-Device-ID":"B"}).status_code == 403

    def push(*items):
        result = client.post("/v1/sync/push", headers=h, json={"device_id":"A","events":items})
        assert result.is_success, result.text
        return result.json()

    assert len(push(sample_event("bad","id"), event(0) | {"payload":{"fields":{"name":"clear"}}})["rejected"]) == 2
    first = push(event(1))
    assert first["accepted"] and first == push(event(1))
    assert push(event(2, obj="b"))["rejected"]
    assert push(event(3))["conflicts"]
    assert push(event(4, size=50, version=1))["accepted"]
    assert client.get("/member/me").json()["used"] == 50
    assert len(push(event(5, obj="b"), event(6, version=2, op="delete"))["accepted"]) == 2
    assert client.get("/member/me").json()["used"] == 40
    with get_sessionmaker()() as db:
        db.execute(update(SyncChange).values(created_at=datetime.now(UTC)-timedelta(days=45)))
        db.commit()
        assert compact(db) == 2
    changes = client.get("/v1/sync/pull",headers=h).json()["changes"]
    assert [x["operation"] for x in changes] == ["delete","upsert"]
    assert changes[0]["payload"]["fields"]["event"] == "6"
    enroll(client, "second@example.org")
    other = exchange(client)
    assert client.get("/v1/space", headers=auth_headers(other["access"])).json()["used"] == 0
    assert client.post("/member/remove", headers=BROWSER, json={"device":"A"}).is_success
    assert client.get("/v1/sync/pull",headers=h).is_success


def test_self_hosted_must_not_encrypt_over_existing_history():
    web = make_client()
    h = auth_headers()
    assert web.post("/v1/sync/push", headers=h, json={"device_id":"A","events":[sample_event("1","obj")]}).is_success
    assert web.get("/v1/space", headers=h).json()["legacy"]
    assert web.post("/v1/space", headers=h, json={"generation":"a"*36,"proof":"a"*64}).status_code == 409
    assert web.get("/member").status_code == 404


def test_read_only_member_audit_on_restored_database(client):
    import sqlite3
    from scripts.check_member_storage import inspect

    enroll(client)
    h = auth_headers(exchange(client)["access"], "A")
    generation = client.get("/v1/space", headers=h).json()["generation"]
    init = {"generation":generation, "proof":"b"*64}
    assert client.post("/v1/space", headers=h, json=init).is_success
    h["X-AIPP-Space"] = generation
    for version in range(46):
        batch = {"device_id":"A", "events":[event(version+1, version=version)]}
        assert client.post("/v1/sync/push", headers=h, json=batch).json()["accepted"]
    restored = sqlite3.connect(":memory:")
    try:
        with get_sessionmaker()() as db:
            db.connection().connection.driver_connection.backup(restored)
        report = inspect(restored, True)
        assert report["integrity_ok"] and report["used_bytes"] == 40
        assert report["busy_objects"] == 1 and report["busy_multi_device_objects"] == 0
        assert report["incorrect_usage"] == report["missing_current_events"] == report["unsealed_rows"] == 0
        assert "test@example.org" not in str(report)
        with pytest.raises(sqlite3.OperationalError):
            restored.execute("UPDATE encrypted_space SET used = 0")
        # Corrupt only the throwaway copy and verify it is rejected.
        restored.execute("PRAGMA query_only=OFF")
        restored.execute("UPDATE encrypted_space SET used = 0")
        restored.execute("UPDATE sync_change SET device_id = 'B' WHERE version = 1")
        restored.execute("DELETE FROM sync_change WHERE version = 46")
        restored.commit()
        report = inspect(restored, True)
        assert report["busy_multi_device_objects"] == 1
        assert report["incorrect_usage"] == report["missing_current_events"] == 1
    finally:
        restored.close()


def test_management_requires_ssh_code_and_web_session(client):
    enroll(client)
    assert client.get("/member/admin/accounts").status_code == 401
    with get_sessionmaker()() as db:
        code = manage(db, "test@example.org", "admin-code", None, "operator", "test")
        db.commit()
    proof = dict(password="sample-password", code=code)
    assert client.post("/member/admin/verify", headers=BROWSER, json=proof).is_success
    assert client.post("/member/admin/verify", headers=BROWSER, json=proof).status_code == 401
    assert len(client.get("/member/admin/accounts").json()) == 1
    url = "/member/admin/accounts"
    change = dict(email="test@example.org", reason="test")
    for action in ["grant", "permanent", "cancel"]:
        assert client.post(url, headers=BROWSER, json=change | dict(action=action,days=30)).is_success
        capacity = client.get("/member/me").json()["capacity"]
        assert capacity == (60 if action == "cancel" else 20_000_000_000)
    assert client.post("/member/logout", headers=BROWSER, json={}).is_success
    assert client.get(url).status_code == 401


def test_directory_filters_paging_and_invitation_lifecycle(client):
    directory = "/member/admin/directory"
    url = "/member/admin/accounts"
    enroll(client, "other@example.org")
    enroll(client)
    assert client.get(directory).status_code == 401
    with get_sessionmaker()() as db:
        code = manage(db, "test@example.org", "admin-code", None, "operator", "test")
        manage(db, "other@example.org", "permanent", None, "operator", "test")
        membership.issue(db, "expired@example.org", "invite", -1)
        for number in range(12):
            manage(db, f"user{number}@example.org", "invite", None, "operator", "test")
        db.commit()
    proof = dict(password="sample-password", code=code)
    assert client.post("/member/admin/verify", headers=BROWSER, json=proof).is_success
    assert client.get(directory, params={"search":"%"}).json()["total"] == 0
    assert client.get(directory + "?search=OTH&status=permanent").json()["total"] == 1
    assert client.get(directory + "?status=free").json()["total"] == 1
    assert client.get(directory + "?status=paid").json()["total"] == 0
    change = dict(reason="test operation", email="test@example.org")
    assert client.post(url, headers=BROWSER, json=change | dict(action="freeze")).status_code == 400
    assert client.post(url, headers=BROWSER, json=change | dict(action="grant", days=30)).is_success
    assert client.get(directory + "?status=paid").json()["total"] == 1
    change["email"] = "new_user@example.org"
    secret = client.post(url, headers=BROWSER, json=change | dict(action="invite")).json()["invite"]
    pending = client.get(directory + "?view=invites&page=2").json()
    assert pending["total"] == 13 and len(pending["rows"]) == 1
    found = client.get(directory + "?view=invites&search=_")
    assert found.json()["total"] == 1 and secret not in found.text
    assert set(found.json()["rows"][0]) == {"email", "expires"}
    revoke = change | dict(action="revoke-invite")
    assert client.post(url, headers=BROWSER, json=revoke).is_success
    assert client.post(url, headers=BROWSER, json=revoke).status_code == 400
    assert client.get(directory + "?view=invites&search=new").json()["total"] == 0
    login = dict(action="invite", email=change["email"], password="sample-password", code=secret)
    assert client.post("/member/login", headers=BROWSER, json=login).status_code == 401
    history = client.get(directory + "?view=history&search=new")
    assert secret not in history.text and code not in history.text
    row = history.json()["rows"][0]
    assert row["reason"] == change["reason"] and row["actor"] == "test@example.org"
    assert row["action"] == "revoke-invite"


def test_legacy_token_cannot_downgrade_encrypted_space():
    client = make_client()
    h = auth_headers()
    init = {"generation":"b"*36, "proof":"a"*64}
    assert client.post("/v1/space", headers=h, json=init).is_success
    body = {"device_id":"A", "events":[sample_event("1","obj")]}
    assert client.post("/v1/sync/push",headers=h,json=body).status_code == 409
    h["X-AIPP-Space"] = init["generation"]
    result = client.post("/v1/sync/push",headers=h,json=body).json()
    assert result["rejected"][0]["reason"] == "encrypted_payload_required"
    assert client.get("/v1/sync/status",headers=h).json()["object_count"] == 0


def test_restart_and_restore_preserve_usage_and_revoke_old_token(client):
    enroll(client)
    session = exchange(client)
    h = auth_headers(session["access"], "A")
    original = client.get("/v1/space", headers=h).json()
    init = {"generation":original["generation"],"proof":"c"*64}
    assert client.post("/v1/space",json=init,headers=h).is_success
    h["X-AIPP-Space"] = init["generation"]
    assert client.post("/v1/sync/push", headers=h, json=dict(device_id="A",events=[event(1)])).json()["accepted"]
    login = dict(email=original["email"], password="sample-password", action="password")
    change = dict(confirm=login["email"], password=login["password"], current=original["account_id"])
    assert client.post("/member/restart", headers=BROWSER, json=change).is_success
    assert client.get("/v1/space",headers=h).status_code == 401
    assert client.post("/member/login",headers=BROWSER,json=login).is_success
    current = client.get("/member/me").json()
    assert current["used"] == 40 and current["space"] != original["account_id"]
    assert client.post("/member/clear", headers=BROWSER, json=change).status_code == 400
    change.update(current=current["space"],restore=original["account_id"])
    assert client.post("/member/restart",headers=BROWSER,json=change).is_success
    assert client.post("/member/login",headers=BROWSER,json=login).is_success
    assert client.get("/member/me").json()["space"] == original["account_id"]
    assert client.get("/v1/space",headers=h).status_code == 401


def test_email_registration_code_single_use(monkeypatch):
    settings = Settings(_env_file=None, database_url="sqlite:///:memory:", members=True,
                        base_url="https://test.local", public_registration=True,
                        resend_key="test", mail_from="test@example.org")
    codes = []
    monkeypatch.setattr(member, "send_mail", lambda _, address, code: codes.append(code))
    with TestClient(create_app(settings), base_url=settings.base_url, headers={"origin":settings.base_url}) as web:
        data = dict(action="register", email="mail@example.org", password="sample-password")
        assert web.post("/member/mail", json=data).is_success
        assert web.post("/member/login", json=data | {"code":codes[0]}).is_success
        assert web.post("/member/login", json=data | {"code":codes[0]}).status_code == 401
        assert web.get("/member/me").json()["email"] == data["email"]
        with get_sessionmaker()() as db:
            assert db.scalar(select(Member)).password != data["password"]
