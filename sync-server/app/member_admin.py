"""Trusted operator console. Run inside the member container through SSH."""
import argparse
from app.services.notify import invalidate_after_commit
import getpass
import json
from datetime import UTC, datetime, timedelta

from sqlalchemy import delete, exists, select
from sqlalchemy.orm import Session

from app import membership as a
from app.config import get_settings
from app.db import configure_database, get_sessionmaker
from app.models import Member, MemberAudit, Space, SyncChange, SyncObject, Ticket, SpaceTransition, SyncAccount, UploadPart


def compact(db: Session, batch: int = 5000) -> int:
    # Keep the latest event (including tombstones) for every identity. A client
    # behind a gap receives the full current object with its original sequence.
    newer = exists().where(
        SyncObject.account_id == SyncChange.account_id,
        SyncObject.object_type == SyncChange.object_type,
        SyncObject.object_id == SyncChange.object_id,
        SyncObject.version > SyncChange.version)
    old = select(SyncChange.seq).join(Space, Space.account_id == SyncChange.account_id).where(
        SyncChange.created_at < datetime.now(UTC) - timedelta(days=30), newer
    ).order_by(SyncChange.seq).limit(batch)
    removed = db.execute(delete(SyncChange).where(SyncChange.seq.in_(old))
                         .execution_options(synchronize_session=False)).rowcount
    db.execute(delete(Ticket).where(Ticket.expires <= a.now()))
    db.execute(delete(SpaceTransition).where(SpaceTransition.expires <= a.now()))
    db.execute(delete(UploadPart).where(UploadPart.expires <= a.now()))
    db.commit()
    return removed


def manage(db: Session, email: str, action: str, days: int | None, actor: str, reason: str) -> str | None:
    user = db.get(Member, email)
    detail = {"reason": reason}
    invite = None
    if action == "admin-code":
        if not user or not user.enabled:
            raise ValueError("需要可用的管理员账号")
        db.execute(delete(Ticket).where(Ticket.email == email, Ticket.purpose == "operator"))
        invite = a.issue(db, email, "operator", 300)
    elif action == "revoke-invite":
        removed = db.execute(delete(Ticket).where(
            Ticket.email == email, Ticket.purpose == "invite", Ticket.expires > a.now()))
        if not removed.rowcount:
            raise ValueError("邀请已失效或已被接受，请刷新列表")
    elif action == "invite":
        if user:
            raise ValueError("账号已存在")
        db.execute(delete(Ticket).where(Ticket.email == email, Ticket.purpose == "invite"))
        invite = a.issue(db, email, "invite", 86400)
    else:
        if not user:
            raise ValueError("账号不存在")
        detail["before"] = [user.enabled, user.expires]
        if action == "grant":
            if not days or not 0 < days <= 36500 or user.expires == -1:
                raise ValueError("请检查 --days 或永久会员状态")
            user.expires = max(user.expires, a.now()) + days * 86400
        elif action == "permanent":
            user.expires = -1
        elif action == "cancel":
            user.expires = 0
        else:
            user.enabled = action == "unfreeze"
            if not user.enabled:
                a.revoke(db, user.account_id)
                db.execute(delete(Ticket).where(Ticket.email == email))
        invalidate_after_commit(db, user.account_id)
        detail["after"] = [user.enabled, user.expires]
    db.add(MemberAudit(email=email, created=a.now(), action=action,
                       actor=actor, detail=detail))
    return invite


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("action", choices=["transition-code", "invite", "list", "grant", "permanent", "cancel",
                                           "freeze", "unfreeze", "compact", "audit", "admin-code"])
    parser.add_argument("email", nargs="?")
    parser.add_argument("--days", type=int)
    parser.add_argument("--reason")
    parser.add_argument("--actor", default=getpass.getuser())
    args = parser.parse_args()
    settings = get_settings()
    settings.validate_bootstrap_security()
    configure_database(settings)
    with get_sessionmaker()() as db:
        if args.action == "compact":
            print(compact(db))
            return
        if args.action == "transition-code" and not settings.members:
            ids = list(db.scalars(select(SyncAccount.id).limit(2)))
            target = args.email or (ids[0] if len(ids) == 1 else None)
            if not target or not db.get(SyncAccount, target):
                parser.error("请指定要迁移的自建账号标识")
            db.execute(delete(Ticket).where(Ticket.purpose == "transition", Ticket.email == target))
            code = a.issue(db, target, "transition", 900)
            db.commit()
            print(code)
            return
        if not settings.members:
            parser.error("会员后台未启用")
        if args.action == "audit":
            for row in db.scalars(select(MemberAudit).order_by(MemberAudit.id.desc()).limit(100)):
                print(row.created, row.actor, row.email, row.action, json.dumps(row.detail, ensure_ascii=False))
            return
        if args.action == "list":
            for user in db.scalars(select(Member).order_by(Member.email)):
                if args.email and args.email != user.email:
                    continue
                print(user.email, user.enabled, user.expires, db.get(Space, user.account_id).used,
                      len(a.devices(db, user.account_id)))
            return
        if not args.email or not args.reason:
            parser.error("请提供账号邮箱和 --reason")
        email = a.email_address(args.email)
        try:
            invite = manage(db, email, args.action, args.days, args.actor, args.reason)
        except ValueError as e:
            parser.error(str(e))
        db.commit()
        if invite:
            print(invite)


if __name__ == "__main__":
    main()
