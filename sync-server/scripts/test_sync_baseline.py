from datetime import UTC, datetime
import sys
from pathlib import Path

import pytest
from sqlalchemy import select

sys.path.insert(0, str(Path(__file__).resolve().parent))
from baseline_fixture import fixture
from sync_baseline import operator, summarize

from app import membership
from app.config import Settings
from app.db import get_sessionmaker
from app.factory import create_app
from app.member_admin import manage
from app.models import Member, SyncDevice, Ticket


@pytest.fixture
def db():
    create_app(Settings(_env_file=None, members=True, bootstrap_token=None,
                        database_url="sqlite:///:memory:", base_url="http://127.0.0.1:18080"))
    with get_sessionmaker()() as session:
        yield session


def test_cleanup_needs_issued_invitation_and_only_removes_its_own_account(db):
    run = "a" * 32
    email = f"sync-p0-{run}@example.invalid"
    membership.create_member(db, "control@example.invalid", "example-password")
    db.commit()
    with pytest.raises(ValueError):
        fixture("cleanup", run)
    code = fixture("invite", run)
    membership.ticket(db, code, "invite")
    membership.create_member(db, email, "example-password")
    db.commit()
    assert fixture("cleanup", run) == fixture("cleanup", run) == "clean"
    db.expire_all()
    assert db.get(Member, "control@example.invalid") is not None
    assert db.get(Member, email) is None
    assert db.scalar(select(Ticket).where(Ticket.email == email)) is None
    with pytest.raises(ValueError):
        fixture("invite", run)


def test_cleanup_refuses_other_devices(db):
    run = "b" * 32
    email = f"sync-p0-{run}@example.invalid"
    fixture("invite", run)
    user = membership.create_member(db, email, "example-password")
    now = datetime.now(UTC)
    db.add(SyncDevice(account_id=user.account_id, id="unexpected", name="unrelated",
                      created_at=now, last_seen_at=now))
    db.commit()
    with pytest.raises(ValueError):
        fixture("cleanup", run)
    db.expire_all()
    assert db.get(Member, email) is not None


def test_cleanup_refuses_new_admin_activity(db):
    run = "c" * 32
    email = f"sync-p0-{run}@example.invalid"
    fixture("invite", run)
    manage(db, email, "invite", None, "another-operator", "manual change")
    db.commit()
    with pytest.raises(ValueError):
        fixture("cleanup", run)
    assert db.scalar(select(Ticket).where(Ticket.email == email)) is not None


def test_cleanup_before_login_invalidates_unused_ticket(db):
    run = "d" * 32
    fixture("invite", run)
    assert fixture("cleanup", run) == "clean"
    assert db.scalar(select(Ticket)) is None


def test_operator_rejects_arguments_outside_fixture_scope():
    with pytest.raises(ValueError):
        operator("-L", "member")
    with pytest.raises(ValueError):
        operator("test", "member; command")
    with pytest.raises(ValueError):
        operator("test", "member")("cleanup", "me@example.org")


def test_summary_counts_retries_and_replay_separately():
    events = [{"stage": "sending", "request_bytes": 500},
              {"stage": "push", "attempt": 1, "ms": 30, "error": "transport"},
              {"stage": "push", "attempt": 2, "ms": 10, "status": 200, "cf_ray": True, "response_bytes": 50},
              {"stage": "replay", "attempt": 1, "ms": 20, "status": 200, "cf_ray": True, "response_bytes": 50},
              {"stage": "confirmed", "objects": 12},
              {"stage": "status", "attempt": 1, "ms": 200, "status": 502, "cf_ray": True},
              {"stage": "status", "attempt": 2, "ms": 120, "status": 200, "cf_ray": True}]
    result = summarize(events)
    assert result["push"] == {"attempts": 2, "retries": 1, "p50_ms": 10, "p95_ms": 30,
                              "response_bytes": 50}
    assert result["replay"]["attempts"] == 1
    assert result["push_request_bytes"] == 500
    assert result["completed_attempts"] == 5
    assert result["cf_responses"] == 4
    assert result["retries_by_stage"] == {"push": 1, "status": 1}
    assert result["failures"] == {"transport": 1, "HTTP 502": 1}
    assert result["confirmed"] == 12 and result["restored"] == 0
