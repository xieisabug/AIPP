import hashlib
import hmac
import time
from uuid import UUID

import pytest

from app.db import get_sessionmaker
from app.models import Webhook, WebhookEvent
from app.tests.test_members import BROWSER, VERIFIER, client, enroll, exchange, grant
from app.tests.test_sync_api import auth_headers, make_client


@pytest.fixture
def endpoint(client):
    enroll(client)
    headers = auth_headers(exchange(client)["access"], "A")
    def management(action, **body):
        response = client.post("/v1/webhooks/manage", headers=headers, json=dict(action=action, **body))
        assert response.status_code == 200, response.text
        return response.json()
    hook = management("create", assistant="stable-id")["id"]
    secret = management("secret", id=hook)["secret"]
    return management, headers, hook, secret


def test_delivery_credentials_payload_and_receipt(client, endpoint):
    management, headers, hook, secret = endpoint
    assert management("create", assistant="stable-id")["id"] == hook
    url = "/hooks/" + hook + "?ref=a&ref=b"
    payload = {"nested": [{"text": "synthetic"}], "values": [1, 3, False]}
    assert client.post(url, json=payload).status_code == 401
    assert client.post(url, headers=headers, json=payload).status_code == 401
    assert client.get("/v1/webhooks", headers=auth_headers(secret, "A")).status_code == 401
    assert client.get("/v1/webhooks", headers={**headers, "X-AIPP-Device-ID": "B"}).status_code == 403
    sender = {"X-Gitlab-Token": secret, "Idempotency-Key": "ci-end", "X-Gitlab-Event": "Pipeline Hook"}
    sent = client.post(url, headers=sender, json=payload)
    assert sent.status_code == 202, sent.text
    assert client.post(url, headers=sender, json=payload).json() == sent.json()
    assert client.post(url, headers=sender, json={}).status_code == 409
    with get_sessionmaker()() as db:
        assert b"synthetic" not in db.get(WebhookEvent, sent.json()["id"]).payload
        assert secret.encode() not in db.get(Webhook, hook).secret
    item = client.get("/v1/webhooks/next?wait=false", headers=headers).json()
    assert item["id"] == sent.json()["id"]
    event = "/v1/webhooks/events/" + item["id"]
    start = client.post(event, headers=headers, json={"status": "running"})
    assert start.json()["input"] == dict(body=payload, event="Pipeline Hook", query={"ref": ["a","b"]})
    assert client.post(event, headers=headers, json={"status": "running"}).status_code == 409
    assert client.get("/v1/webhooks/next?wait=false", headers=headers).json() is None
    assert client.post(event, headers=headers, json={"status": "delivered"}).is_success
    listing = client.get("/v1/webhooks", headers=headers)
    assert listing.json()[0]["events"][0]["status"] == "delivered"
    assert secret not in listing.text and "synthetic" not in listing.text


def test_signatures_form_rotation_pause_revocation_and_delete(client, endpoint):
    manage, headers, hook, secret = endpoint
    url = "/hooks/" + hook
    data = b"field=1&field=2&empty="
    signed = {"Content-Type":"application/x-www-form-urlencoded", "X-Hub-Signature-256":
              "sha256=" + hmac.new(secret.encode(), data, hashlib.sha256).hexdigest()}
    assert client.post(url, headers=signed, content=data+b"x").status_code == 401
    sent = client.post(url, headers=signed, content=data)
    assert sent.status_code == 202
    result = client.post("/v1/webhooks/events/"+sent.json()["id"], headers=headers, json={"status":"running"})
    assert result.json()["input"]["body"] == {"field":["1","2"], "empty":""}
    assert client.post(url, headers={"Authorization":"Bearer "+secret}, json=[1]).is_success
    manage("rotate", id=hook)
    assert client.post(url, headers=signed, content=data).status_code == 401
    key = {"X-Webhook-Token": manage("secret", id=hook)["secret"]}
    assert client.post(url, headers=key, json={}).is_success
    manage("pause_all")
    assert client.post(url, headers=key, json={}).status_code == 404
    manage("resume", id=hook)
    assert client.get("/v1/webhooks/next?wait=false", headers=headers).json() is None
    manage("delete", id=hook)
    assert client.post(url, headers=key, json={}).status_code == 404
    other = manage("create", assistant="second")["id"]
    new_key = {"X-Webhook-Token": manage("secret", id=other)["secret"]}
    client.post("/member/remove", headers=BROWSER, json={"device":"A"}).raise_for_status()
    assert not client.post("/hooks/"+other, headers=new_key, json={}).is_success
    assert client.get("/v1/webhooks", headers=headers).status_code == 401


def test_reauthorize_keeps_queue_quota_and_paused_hooks(client, endpoint):
    manage, old, hook, key = endpoint
    other = manage("create", assistant="paused")["id"]
    manage("pause", id=other)
    url = "/hooks/" + hook
    sender = {"X-Webhook-Token": key, "Idempotency-Key": "job-1"}
    first = client.post(url, headers=sender, json={"job": 1}).raise_for_status().json()
    session = exchange(client)
    assert client.get("/v1/webhooks", headers=old).status_code == 401
    current = auth_headers(exchange(client)["access"], "A")
    assert client.post("/member/refresh", json={"refresh": session["refresh"]}).status_code == 401
    assert client.post(url, headers=sender, json={"job": 1}).json() == first
    listing = client.get("/v1/webhooks?summary=true", headers=current).json()
    assert {h["id"]: h["enabled"] for h in listing["hooks"]} == {hook: True, other: False}
    assert listing["quota"]["used"] == 1
    assert client.get("/v1/webhooks/next", headers=current).json()["id"] == first["id"]
    notification = client.get("/v1/sync/notify?sync=false&webhooks=true", headers=current)
    assert notification.text == "event: webhook_ready\ndata: {}\n\n"
    claimed = client.post("/v1/webhooks/events/" + first["id"], headers=current, json={"status": "running"})
    assert claimed.json()["input"]["body"] == {"job": 1}
    assert client.post(url, headers={"X-Webhook-Token": key}, json={"job": 2}).status_code == 202


@pytest.mark.parametrize("remove", [True, False])
def test_revoke_then_reauthorize_does_not_restore_pending_events(client, endpoint, remove):
    _, headers, hook, key = endpoint
    url = "/hooks/" + hook
    sender = {"X-Webhook-Token": key}
    client.post(url, headers=sender, json={}).raise_for_status()
    if remove:
        client.post("/member/remove", headers=BROWSER, json={"device": "A"}).raise_for_status()
    else:
        client.post("/member/disconnect", headers=headers).raise_for_status()
    current = auth_headers(exchange(client)["access"], "A")
    assert client.post(url, headers=sender, json={}).status_code == 404
    assert client.get("/v1/webhooks", headers=current).json()[0]["events"][0]["status"] == "cancelled"
    client.post("/v1/webhooks/manage", headers=current, json={"action": "resume", "id": hook}).raise_for_status()
    assert client.get("/v1/webhooks/next", headers=current).json() is None


def test_same_second_fifo_across_hooks_and_newest_first_in_list(client, endpoint, monkeypatch):
    manage, headers, hook, key = endpoint
    other = manage("create", assistant="another")["id"]
    keys = {hook: key, other: manage("secret", id=other)["secret"]}
    now = time.time()
    monkeypatch.setattr(time, "time", lambda: now)
    # Each request may also generate a fallback delivery ID.
    ids = iter(UUID(int=n) for n in range(100, 0, -1))
    monkeypatch.setattr("app.routes.webhooks.uuid4", lambda: next(ids))
    expected = []
    for i, target in enumerate([hook, other, hook, hook]):
        sender = {"X-Webhook-Token": keys[target], "Idempotency-Key": str(i)}
        result = client.post("/hooks/" + target, headers=sender, json={"seq": i}).raise_for_status()
        expected.append(result.json()["id"])
    for i, event_id in enumerate(expected):
        assert client.get("/v1/webhooks/next", headers=headers).json()["id"] == event_id
        path = "/v1/webhooks/events/" + event_id
        claimed = client.post(path, headers=headers, json={"status": "running"}).raise_for_status()
        assert claimed.json()["input"]["body"] == {"seq": i}
        client.post(path, headers=headers, json={"status": "delivered"}).raise_for_status()
    hooks = client.get("/v1/webhooks", headers=headers).json()
    events = next(h["events"] for h in hooks if h["id"] == hook)
    assert [e["id"] for e in events] == [expected[3], expected[2], expected[0]]
    assert {e["created"] for e in events} == {int(now)}


def test_self_hosted_has_no_public_inbox():
    assert make_client().post("/hooks/no",json={}).status_code == 404


def test_waiting_device_is_woken_by_script_post(client, endpoint, monkeypatch):
    from concurrent.futures import ThreadPoolExecutor
    from threading import Event

    _, headers, hook, key = endpoint
    waiting = Event()
    hub = client.app.state.notify_hub
    original = hub.subscribe

    async def subscribe(account):
        queue = await original(account)
        original_get = queue.get
        async def get():
            waiting.set()
            return await original_get()
        queue.get = get
        return queue

    monkeypatch.setattr(hub, "subscribe", subscribe)
    with ThreadPoolExecutor(max_workers=1) as pool:
        pending = pool.submit(client.get, "/v1/sync/notify?sync=false&webhooks=true", headers=headers)
        assert waiting.wait(3)
        event = client.post("/hooks/" + hook, headers={"Authorization": "Bearer " + key},
                            json={"message":"finished"})
        assert pending.result(timeout=5).text == "event: webhook_ready\ndata: {}\n\n"
        assert client.get("/v1/webhooks/next", headers=headers).json()["id"] == event.json()["id"]


def test_account_isolation_and_overlapping_device_names(client, endpoint):
    manage, headers, hook, key = endpoint
    url = "/hooks/" + hook
    event = client.post(url, json={"status": "failed"}, headers={"X-Webhook-Token":key}).json()["id"]
    client.cookies.clear()
    enroll(client, "other@example.org")
    other = auth_headers(exchange(client)["access"], "A")
    assert client.get("/v1/webhooks", headers=other).json() == []
    assert client.get("/v1/webhooks/next?wait=false", headers=other).json() is None
    for action in ("secret", "pause", "resume", "delete", "rotate"):
        assert client.post("/v1/webhooks/manage", headers=other, json=dict(action=action,id=hook)).status_code == 404
    assert client.post("/v1/webhooks/events/"+event, headers=other, json={"status":"running"}).status_code == 404
    assert client.get("/v1/webhooks/next?wait=false", headers=headers).json()["id"] == event
    new = client.post("/v1/webhooks/manage", headers=other, json={"action":"create","assistant":"stable-id"})
    assert new.json()["id"] != hook


def test_expiry_invalid_content_and_request_limit(client, endpoint):
    from app.routes.webhooks import DAY, expire

    manage, headers, hook, key = endpoint
    url = "/hooks/" + hook
    sender = {"Authorization":"Bearer "+key, "Content-Type":"application/json"}
    assert client.post(url, headers=sender, content=b"{").status_code == 400
    assert client.post(url, headers=sender, content=b"x" * (1024*1024+1)).status_code == 413
    assert client.post(url, headers=sender, json={"x":1}).status_code == 202
    with get_sessionmaker()() as db:
        item = db.query(WebhookEvent).one()
        item.created -= DAY + 1
        db.commit()
        expire(db)
        db.commit()
        assert item.status == "expired" and item.payload is None
    assert client.get("/v1/webhooks/next?wait=false", headers=headers).json() is None


def test_recreate_on_replacement_device_does_not_inherit_previous_secret(client, endpoint):
    _, _, hook, secret = endpoint
    client.post("/member/remove", headers=BROWSER, json={"device":"A"}).raise_for_status()
    code = grant(client, "B").json()["code"]
    session = client.post("/member/exchange", json=dict(code=code, verifier=VERIFIER)).json()
    headers = auth_headers(session["access"], "B")
    assert client.get("/v1/webhooks", headers=headers).json() == []
    new = client.post("/v1/webhooks/manage", headers=headers,
                      json={"action":"create", "assistant":"stable-id"}).json()
    assert new["id"] != hook
    for url in (hook, new["id"]):
        assert not client.post("/hooks/" + url, headers={"X-Webhook-Token":secret}, json={}).is_success


def test_monthly_receipts_survive_delete_and_retry_and_reset_at_beijing_midnight(client, endpoint):
    from datetime import datetime, UTC
    from app.services.webhook_quota import month_start
    from app.models import WebhookUsage

    manage, headers, hook, key = endpoint
    settings = client.app.state.settings
    settings.free_webhook_monthly = 1
    url = "/hooks/" + hook
    sender = {"Authorization": "Bearer " + key, "Idempotency-Key": "1"}
    first = client.post(url, json={}, headers=sender)
    assert first.status_code == 202
    assert client.post(url, json={}, headers=sender).json() == first.json()
    assert client.post(url, json={}, headers={**sender, "Idempotency-Key":"2"}).status_code == 429
    summary = client.get("/v1/webhooks?summary=true", headers=headers).json()
    assert summary["hooks"][0]["used"] == summary["quota"]["used"] == 1
    manage("delete", id=hook)
    new = manage("create", assistant="other")["id"]
    new_headers = {"X-Webhook-Token":manage("secret", id=new)["secret"]}
    assert client.post("/hooks/"+new, json={}, headers=new_headers).status_code == 429
    boundary = int(datetime(2026, 12, 31, 16, tzinfo=UTC).timestamp())
    assert month_start(boundary) == boundary > month_start(boundary-1)
    with get_sessionmaker()() as db:
        db.query(WebhookUsage).one().created = summary["quota"]["month"] - 1
        db.commit()
    assert client.post("/hooks/"+new, json={}, headers=new_headers).status_code == 202


def test_entry_limits_downgrade_and_slot_swap(client, endpoint):
    from app.models import Member
    manage, headers, first, key = endpoint
    a = manage("create", assistant="a")["id"]
    b = manage("create", assistant="b")["id"]
    manage("pause", id=b)
    def create():
        return client.post("/v1/webhooks/manage", headers=headers, json=dict(action="create",assistant="c"))
    assert create().status_code == 409
    manage("resume", id=b)
    def plan(expires):
        with get_sessionmaker()() as db:
            db.query(Member).one().expires = expires
            db.commit()
        return client.get("/v1/webhooks?summary=true", headers=headers).json()
    import time
    assert plan(int(time.time())+3600)["quota"]["monthly"] == 20000
    policy = plan(-1)["quota"]
    assert (policy["hooks"], policy["monthly"], policy["minute"], policy["pending"], policy["bytes"]) == (
        20, 20000, 60, 200, 1048576)
    c = create().json()["id"]
    assert client.post("/hooks/"+first, json="x"*262144, headers={"X-Webhook-Token":key}).status_code == 202
    data = plan(1)
    assert [h["id"] for h in data["hooks"] if h["enabled"]] == [first, a, b]
    assert not data["hooks"][-1]["enabled"]
    assert data["quota"]["used"] == 1
    assert client.post("/v1/webhooks/manage", headers=headers, json=dict(action="resume",id=c)).status_code == 409
    manage("pause", id=a)
    manage("resume", id=c)
    assert client.post("/hooks/"+first, json="x"*262144, headers={"X-Webhook-Token":key}).status_code == 413


def test_minute_and_backlog_are_shared_between_hooks(client, endpoint):
    manage, headers, hook, key = endpoint
    settings = client.app.state.settings
    settings.free_webhook_minute = 1
    settings.free_webhook_pending = 1
    second = manage("create", assistant="second")["id"]
    assert client.post("/hooks/"+hook, json={}, headers={"X-Webhook-Token":key}).status_code == 202
    token = manage("secret", id=second)["secret"]
    def send():
        return client.post("/hooks/"+second, json={}, headers={"X-Webhook-Token":token})
    assert "每分钟" in send().json()["detail"]
    settings.free_webhook_minute = 2
    assert "待处理" in send().json()["detail"]
    manage("pause", id=hook)
    assert send().status_code == 202
    assert client.get("/v1/webhooks?summary=true", headers=headers).json()["quota"]["used"] == 2


def test_continuous_notifications_filter_device_and_skip_database_on_ping(client, endpoint, monkeypatch):
    from app.services.notify import NotifyPayload
    from sqlalchemy import event
    from app.db import get_engine
    _, headers, hook, key = endpoint
    hub = client.app.state.notify_hub
    original = hub.subscribe
    statements = []
    def capture(*_):
        statements.append(1)
    event.listen(get_engine(), "before_cursor_execute", capture)
    async def subscribe(account):
        queue = await original(account)
        frames = iter([None, NotifyPayload(1, "A"), NotifyPayload(4, "B"),
                       NotifyPayload(0, "B", "webhook_ready"), NotifyPayload(0, "A", "webhook_ready"),
                       NotifyPayload(0, kind="invalidate")])
        async def get():
            frame = next(frames)
            if frame is None:
                statements.clear()
                raise TimeoutError
            if frame.cursor == 1:
                assert statements == []
            return frame
        queue.get = get
        return queue
    monkeypatch.setattr(hub, "subscribe", subscribe)
    try:
        result = client.get("/v1/sync/notify?continuous=true&webhooks=true", headers=headers)
        assert result.text.count("event: sync") == 1
        assert result.text.count("event: webhook_ready") == 1
        assert ": ping" in result.text and "event: ready" in result.text
        assert '"cursor":4' in result.text
        assert hub._subs == {}
        assert client.post("/hooks/"+hook, json={}, headers={"X-Webhook-Token":key}).is_success
        catchup = client.get("/v1/sync/notify?continuous=true&sync=false&webhooks=true", headers=headers)
        assert "event: sync" not in catchup.text
        assert catchup.text.count("event: webhook_ready") == 2
        assert key not in catchup.text and hook not in catchup.text
    finally:
        event.remove(get_engine(), "before_cursor_execute", capture)



def test_quota_threshold_warnings_are_separate_from_external_input(client, endpoint):
    _, headers, hook, key = endpoint
    client.app.state.settings.free_webhook_monthly = 5
    for i, level in enumerate([None, None, None, 80, 100]):
        posted = client.post("/hooks/"+hook, headers={"X-Webhook-Token": key},
                             json={"quota_warning": 900, "batch": i})
        claim = client.post("/v1/webhooks/events/"+posted.json()["id"],
                            headers=headers, json={"status": "running"}).json()
        assert claim.get("quota_warning") == level
        assert claim["input"]["body"] == {"quota_warning": 900, "batch": i}
        assert "quota_warning" not in claim["input"]


def test_sse_revoke_closes_idle_stream_without_another_event(client, endpoint, monkeypatch):
    from concurrent.futures import ThreadPoolExecutor
    from threading import Event
    import asyncio

    _, headers, _, _ = endpoint
    hub = client.app.state.notify_hub
    original = hub.subscribe
    waiting = Event()

    async def subscribe(account):
        queue = await original(account)
        original_get = queue.get

        async def get():
            waiting.set()
            try:
                return await asyncio.wait_for(original_get(), 4)
            except TimeoutError:
                pytest.fail("revocation did not wake the live stream")

        queue.get = get
        return queue

    monkeypatch.setattr(hub, "subscribe", subscribe)
    with ThreadPoolExecutor(max_workers=1) as pool:
        pending = pool.submit(client.get, "/v1/sync/notify?continuous=true&webhooks=true", headers=headers)
        assert waiting.wait(3)
        client.post("/member/remove", headers=BROWSER, json={"device": "A"}).raise_for_status()
        assert pending.result(timeout=3).text == "event: ready\ndata: 60\n\n"
    assert not hub._subs
