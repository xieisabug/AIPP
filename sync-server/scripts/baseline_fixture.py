"""Operator-only fixture lifecycle. Does not receive or relay sync requests."""
import re
import sys

from sqlalchemy import delete, select

from app import membership
from app.config import get_settings
from app.db import get_sessionmaker
from app.member_admin import manage
from app.models import (ArchivedSpace, DeviceSession, Member, MemberAudit, Space, SyncAccount,
                        SyncChange, SyncDevice, SyncObject, SyncToken, Ticket)

ACTOR = "sync-p0-runner"


def fixture(action, run_id):
    if not re.fullmatch(r"[a-f0-9]{32}", run_id):
        raise ValueError("invalid run id")
    email = f"sync-p0-{run_id}@example.invalid"
    with get_sessionmaker()() as db:
        history = list(db.execute(select(MemberAudit.actor, MemberAudit.action).where(
            MemberAudit.email == email).order_by(MemberAudit.id)).tuples())
        user = db.get(Member, email)
        if action == "invite":
            if history or user or db.scalar(select(Ticket.digest).where(Ticket.email == email)):
                raise ValueError("fixture already exists")
            code = manage(db, email, "invite", None, ACTOR, "disposable sync baseline")
            db.commit()
            return code
        issued = [(ACTOR, "invite")]
        if action != "cleanup" or history not in (issued, issued + [(ACTOR, "cleanup")]):
            raise ValueError("missing baseline invitation record")
        if len(history) == 2:
            if user:
                raise ValueError("unexpected account after cleanup")
            return "clean"
        if user:
            account = user.account_id
            membership.lock_account(db, account)
            devices = set(db.scalars(select(SyncDevice.id).where(SyncDevice.account_id == account)))
            if not devices.issubset({"p0-source", "p0-target"}) or db.scalar(
                select(ArchivedSpace.account_id).where(ArchivedSpace.email == email)
            ):
                raise ValueError("refusing to remove non-fixture data")
            tokens = select(SyncToken.id).where(SyncToken.account_id == account)
            db.execute(delete(DeviceSession).where(DeviceSession.token_id.in_(tokens)))
            for table in (SyncDevice, SyncChange, SyncObject, SyncToken, Space, Member):
                db.execute(delete(table).where(table.account_id == account))
            db.execute(delete(SyncAccount).where(SyncAccount.id == account))
        db.execute(delete(Ticket).where(Ticket.email == email))
        if user and db.get(SyncAccount, account) is not None:
            raise RuntimeError("fixture account still exists")
        if db.get(Member, email) or db.scalar(select(Ticket.digest).where(Ticket.email == email)):
            raise RuntimeError("fixture member or invitation still exists")
        db.add(MemberAudit(email=email, actor=ACTOR, created=membership.now(),
                           action="cleanup", detail={"reason": "finished sync baseline"}))
        db.commit()
        return "clean"


if __name__ == "__main__":
    settings = get_settings()
    if not settings.members or settings.base_url.rstrip("/") != "https://aipp.xiejingyang.com":
        raise SystemExit("unexpected member service")
    print(fixture(*sys.argv[1:]))
