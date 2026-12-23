from fastapi import APIRouter, Depends, HTTPException
from pydantic import BaseModel, Field
from sqlalchemy import select
from sqlalchemy.orm import Session

from app.auth import AuthContext, require_auth
from app.config import Settings, get_settings
from app.db import get_db
from app.membership import archived_bytes, benefits, lock_account
from app.routes.transition import check_writable
from app.models import FormerGeneration, Member, Space, SyncObject

router = APIRouter(prefix="/v1/space")


@router.get("")
def describe(auth: AuthContext = Depends(require_auth), settings: Settings = Depends(get_settings),
             db: Session = Depends(get_db)):
    space = db.get(Space, auth.account_id)
    user = db.scalar(select(Member).where(Member.account_id == auth.account_id))
    return dict(account_id=auth.account_id, generation=space.generation if space else None,
                predecessors=list(db.scalars(select(FormerGeneration.generation).where(
                    FormerGeneration.account_id == auth.account_id))),
                proof=space.proof if space else None,
                used=(space.used if space else 0) + (archived_bytes(db, user.email) if user else 0),
                capacity=benefits(user, settings)[0] if user else None,
                email=user.email if user else None, expires=user.expires if user else None,
                legacy=not space and db.scalar(select(SyncObject.object_id).where(
                    SyncObject.account_id == auth.account_id).limit(1)) is not None)


class Init(BaseModel):
    generation: str = Field(pattern=r"^[0-9a-f-]{36}$")
    proof: str = Field(pattern=r"^[a-f0-9]{64}$")


@router.post("")
def initialize(body: Init, auth: AuthContext = Depends(require_auth), db: Session = Depends(get_db)):
    lock_account(db, auth.account_id)
    check_writable(db, auth.account_id)
    space = db.get(Space, auth.account_id)
    if space and (space.generation != body.generation or space.proof not in (None, body.proof)):
        raise HTTPException(409, "其他设备已初始化空间，请导入已有密钥")
    if not space:
        if db.scalar(select(SyncObject.object_id).where(SyncObject.account_id == auth.account_id).limit(1)):
            raise HTTPException(409, "请在已同步的设备上选择「迁移到全量加密」")
        space = Space(account_id=auth.account_id, generation=body.generation)
        db.add(space)
    space.proof = body.proof
    db.commit()
    return {"ok": True}
