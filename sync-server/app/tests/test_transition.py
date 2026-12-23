"""Exercise the real FastAPI/SQLite cutover and a quarantined offline recovery."""
from uuid import uuid4

from sqlalchemy import select, update

from app import membership
from app.db import get_sessionmaker
from app.models import SpaceTransition, StagedObject, SyncChange
from app.tests.test_sync_api import make_client, auth_headers, sample_event
from app.tests.test_members import BROWSER, client, enroll, exchange, event


def call(web, headers, job, op, status=200, **kwargs):
    response = web.post("/v1/space/transition/"+op, headers=headers, json=job | kwargs)
    assert response.status_code == status, (op, response.text)
    return response.json()


def grant(account):
    with get_sessionmaker()() as db:
        code = membership.issue(db, account, "transition", 900)
        db.commit()
        return code


def rewrite(changes):
    rows = []
    for row in changes:
        value = event(row["seq"], version=row["version"]-1, op=row["operation"])
        value["object_id"] = f"{row['seq']:064x}"
        rows.append({"seq":row["seq"],"event":value})
    return rows


def test_rekey_does_not_budget_base64_expansion_twice(monkeypatch):
    from app.routes import transition

    web = make_client()
    h = auth_headers(device_id="A")
    original = sample_event("large", "1")
    original["payload"]["fields"]["name"] = "x" * 5000
    assert web.post("/v1/sync/push", headers=h, json={"device_id": "A", "events": [original]}).json()["accepted"]
    job = dict(account="acct-a", source=None, generation=str(uuid4()), proof="a"*64)
    call(web, h, job, "start", cursor=1, code=grant("acct-a"))
    assert transition.LEGACY_LIMIT > 48_680_714
    assert transition.ENVELOPE_LIMIT > 64_908_000
    monkeypatch.setattr(transition, "LEGACY_LIMIT", 4096)
    call(web, h, job, "page", 413)
    monkeypatch.setattr(transition, "LEGACY_LIMIT", 6000)
    rows = rewrite(call(web, h, job, "page")["changes"])
    rows[0]["event"] = event(1, size=5200)
    staged = call(web, h, job, "stage", rows=rows)
    call(web, h, job, "verify", receipt=staged["receipt"])
    call(web, h, job, "commit")
    new = job | dict(source=job["generation"], generation=str(uuid4()), proof="b"*64)
    call(web, h, new, "start", cursor=1, code=grant("acct-a"))
    assert len(call(web, h, new, "page")["changes"][0]["payload"]["fields"]["box"]) > 6000


def test_legacy_read_only_resume_tombstones_cutover_then_rotate():
    web = make_client()
    h = auth_headers(device_id="A")
    events = [sample_event(str(i),str(i)) for i in range(130)]
    events.append(sample_event("update","1",1))
    events.append({"event_id":"remove","object_type":"conversation","object_id":"2",
                   "base_version":1,"operation":"delete"})
    push = {"device_id":"A","events":events}
    assert len(web.post("/v1/sync/push",headers=h,json=push).json()["accepted"]) == 132
    job = dict(account="acct-a",source=None,generation=str(uuid4()),proof="a"*64)
    call(web,h,job,"start",401,cursor=132,code="incorrect")
    code = grant("acct-a")
    call(web,h,job,"start",409,cursor=1,code=code)
    assert call(web,h,job,"start",cursor=132,code=code) == {"total":130,"done":0}
    assert web.post("/v1/sync/push",headers=h,json=push).status_code == 423
    call(web,h,job,"commit",409)
    call(web,h,job | {"account":"other"},"page",403)
    batch = call(web,h,job,"page")["changes"]
    assert len(batch) == 128
    rows = rewrite(batch)
    call(web,h,job,"stage",409,rows=rows[::-1])
    first = call(web,h,job,"stage",rows=rows)
    assert first["changes"][0]["payload"] == rows[0]["event"]["payload"]
    call(web,h,job,"verify",409,receipt="bad")
    receipt = call(web,h,job,"stage",rows=rows)["receipt"]
    call(web,h,job,"verify",409,receipt=first["receipt"])
    call(web,h,job,"verify",receipt=receipt)
    assert call(web,h,job,"start")["done"] == 128
    batch = call(web,h,job,"page")["changes"]
    assert batch[-1]["operation"] == "delete" and batch[-1]["version"] == 2
    result = call(web,h,job,"stage",rows=rewrite(batch))
    call(web,h,job,"verify",receipt=result["receipt"])
    call(web,h,job,"commit")
    call(web,h,job,"commit")
    assert web.get("/v1/sync/pull",headers=h).status_code == 409
    assert web.post("/v1/sync/push",headers=h,json=push).status_code == 409
    old = h | {"X-AIPP-Space":job["generation"]}
    current = web.get("/v1/sync/pull?limit=200",headers=old).json()["changes"]
    assert len(current)==130 and current[-1]["seq"]==132 and current[-1]["operation"]=="delete"
    assert all(c["object_type"]=="sealed.v1" for c in current)
    with get_sessionmaker()() as db:
        assert not db.scalar(select(StagedObject))
        assert not db.scalar(select(SyncChange).where(SyncChange.object_type!="sealed.v1"))
    new = job | dict(source=job["generation"],generation=str(uuid4()),proof="b"*64)
    call(web,h,new,"start",401,code=code,cursor=132)
    call(web,h,new,"start",code=grant("acct-a"),cursor=132)
    for _ in range(2):
        batch = call(web,h,new,"page")["changes"]
        receipt = call(web,h,new,"stage",rows=rewrite(batch))["receipt"]
        call(web,h,new,"verify",receipt=receipt)
    call(web,h,new,"commit")
    info = web.get("/v1/space",headers=h).json()
    assert info["used"] == 129*40 and info["predecessors"] == [job["generation"]]
    assert web.get("/v1/sync/pull",headers=old).status_code == 409


def test_abort_and_expiry_restore_writes_without_changing_original():
    web = make_client()
    h = auth_headers(device_id="A")
    push = dict(device_id="A",events=[sample_event("one","id")])
    web.post("/v1/sync/push",headers=h,json=push)
    job = dict(account="acct-a",source=None,generation=str(uuid4()),proof="a"*64)
    for cancel in (True,False):
        call(web,h,job,"start",code=grant("acct-a"),cursor=1)
        call(web,h,job,"stage",rows=rewrite(call(web,h,job,"page")["changes"]))
        if cancel:
            call(web,h,job,"abort")
        else:
            with get_sessionmaker()() as db:
                db.execute(update(SpaceTransition).values(expires=0))
                db.commit()
        assert web.post("/v1/sync/push",headers=h,json=push).json()["accepted"]
        assert web.get("/v1/sync/pull",headers=h).json()["changes"][0]["payload"] == push["events"][0]["payload"]
        with get_sessionmaker()() as db:
            assert not db.scalar(select(StagedObject))


def test_member_code_password_and_clear_cancel_staged_job(client):
    enroll(client)
    h = auth_headers(exchange(client)["access"], "A")
    info = client.get("/v1/space",headers=h).json()
    assert client.post("/v1/space",headers=h,json=dict(generation=info["generation"],proof="a"*64)).is_success
    body = dict(confirm=info["email"],current=info["account_id"],password="sample-password")
    url="/member/transition-code"
    assert client.post(url,headers=BROWSER,json=body | {"password":"wrong-pass"}).status_code == 403
    code=client.post(url,headers=BROWSER,json=body).json()["code"]
    job=dict(account=info["account_id"],source=info["generation"],generation=str(uuid4()),proof="b"*64)
    call(client,h,job,"start",cursor=0,code=code)
    assert client.post("/member/clear",headers=BROWSER,json=body).is_success
    call(client,h,job,"commit",401)
    with get_sessionmaker()() as db:
        assert not db.scalar(select(SpaceTransition))
