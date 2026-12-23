"""Member accounts, single-use grants and encrypted space metadata."""
from alembic import op
from sqlalchemy import select

from app.models import DeviceSession, Member, MemberAudit, Space, Ticket

revision = "0008_encrypted_spaces"
down_revision = "0007_proactive_owner"
branch_labels = None
depends_on = None


def upgrade():
    for model in (Space, Member, Ticket, DeviceSession, MemberAudit):
        model.__table__.create(op.get_bind(), checkfirst=True)


def downgrade():
    tables = (DeviceSession, MemberAudit, Ticket, Member, Space)
    for model in tables:
        if op.get_bind().execute(select(model.__table__).limit(1)).first():
            raise RuntimeError("Refusing to remove space protection. Restore a verified pre-upgrade backup.")
    for model in tables:
        model.__table__.drop(op.get_bind())
