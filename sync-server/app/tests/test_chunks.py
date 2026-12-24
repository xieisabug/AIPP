from hashlib import sha256
from uuid import uuid4

from sqlalchemy import select, update

from app.db import get_sessionmaker
from app.models import UploadPart
from app.routes.chunks import PART
from app.tests.test_members import event
from app.tests.test_sync_api import auth_headers, make_client


def service():
    client = make_client()
    generation = str(uuid4())
    headers = auth_headers(device_id="A") | {"X-AIPP-Space": generation}
    assert client.post("/v1/space", json={"generation": generation, "proof": "a" * 64},
                       headers=headers).is_success
    assert client.get("/v1/sync/status", headers=headers).json()["transfer_version"] == 1
    return client, headers


def test_resume_publish_replay_and_download():
    client, h = service()
    data = b"abcd" * (PART // 2) + b"xyz"
    digest = sha256(data).hexdigest()
    url = f"/v1/sync/chunks/upload/{digest}?total={len(data)}"
    item = event(1)
    item["payload"]["fields"] = {"event": "1", "upload": digest, "codec": "zlib1"}

    def commit():
        return client.post("/v1/sync/push", headers=h, json={"events": [item], "device_id": "A"})

    assert client.put(url + "&offset=0", content=data[:PART], headers=h).json()["offset"] == PART
    assert client.get(url, headers=h).json()["offset"] == PART
    assert client.get(url, headers=h | {"X-AIPP-Device-ID": "B"}).json()["offset"] == 0
    assert client.get(url, headers=h | {"X-AIPP-Space": "other"}).status_code == 409
    assert client.get(url).status_code == 401
    assert client.put(url + "&offset=0", content=data[:PART], headers=h).is_success
    assert client.put(url + "&offset=0", content=b"z" * PART, headers=h).status_code == 409
    assert client.put(url + f"&offset={PART*2}", content=b"xyz", headers=h).status_code == 409
    assert commit().status_code == 409
    assert client.get("/v1/sync/status", headers=h).json()["latest_cursor"] == 0
    assert client.get("/v1/space", headers=h).json()["used"] == 0
    for pos in (PART, PART * 2):
        assert client.put(url + f"&offset={pos}", content=data[pos:pos+PART], headers=h).is_success
    receipt = commit().json()
    assert len(receipt["accepted"]) == 1
    assert client.get(url, headers=h).json()["offset"] == 0
    assert commit().json() == receipt
    assert client.get("/v1/space", headers=h).json()["used"] == len(data)
    assert client.get("/v1/sync/pull", headers=h).status_code == 409
    reader = h | {"X-AIPP-Device-ID": "B"}
    page = client.get("/v1/sync/pull?max_bytes=4096", headers=reader)
    assert len(page.content) <= 4096
    change = page.json()["changes"][0]
    assert change["payload"]["fields"]["download"] == {"bytes": len(data), "sha256": digest}
    get = f"/v1/sync/chunks/download/{change['seq']}"
    assert client.get(get + "?offset=1", headers=reader).status_code == 416
    assert client.get(get + "?offset=0", headers=h | {"X-AIPP-Space": "other"}).status_code == 409
    restored = bytearray()
    while len(restored) < len(data):
        part = client.get(get + f"?offset={len(restored)}", headers=reader)
        assert part.headers["x-aipp-part"] == sha256(part.content).hexdigest()
        restored.extend(part.content)
    assert restored == data


def test_expiry_and_invalid_digest_cannot_publish():
    client, h = service()
    digest = "0" * 64
    url = f"/v1/sync/chunks/upload/{digest}?total=64"
    assert client.put(url + "&offset=0", content=b"x"*64, headers=h).is_success
    item = event(2)
    item["payload"]["fields"] = {"event": "2", "upload": digest}
    assert client.post("/v1/sync/push", headers=h,
                       json={"events": [item], "device_id": "A"}).status_code == 409
    with get_sessionmaker()() as db:
        assert db.scalar(select(UploadPart)) is not None
        db.execute(update(UploadPart).values(expires=0))
        db.commit()
    assert client.get(url, headers=h).json()["offset"] == 0
    assert client.get("/v1/space", headers=h).json()["used"] == 0


def test_byte_budget_preserves_order_and_legacy_readers():
    client, h = service()
    items = [event(i, size=1200, obj=str(i)) for i in range(1, 6)]
    assert len(client.post("/v1/sync/push", headers=h,
                           json={"device_id":"A", "events":items}).json()["accepted"]) == 5
    before = client.get("/v1/sync/pull", headers=h).json()["changes"]
    assert len(before) == 5
    cursor, results = 0, []
    for _ in range(5):
        page = client.get(f"/v1/sync/pull?max_bytes=4096&cursor={cursor}", headers=h)
        assert len(page.content) <= 4096
        body = page.json()
        results.extend(body["changes"])
        assert cursor < body["cursor"] == results[-1]["seq"]
        cursor = body["cursor"]
        if not body["has_more"]:
            break
    assert results == before and not body["has_more"]
