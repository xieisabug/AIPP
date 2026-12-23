"""Keep inaccessible spaces when the owner starts over."""
from alembic import op
from sqlalchemy import select

from app.models import ArchivedSpace

revision = "0009_archived_space"
down_revision = "0008_encrypted_spaces"
branch_labels = None
depends_on = None


def upgrade():
    ArchivedSpace.__table__.create(op.get_bind(), checkfirst=True)


def downgrade():
    if op.get_bind().execute(select(ArchivedSpace.__table__).limit(1)).first():
        raise RuntimeError("Archived spaces must remain associated with their owner")
    ArchivedSpace.__table__.drop(op.get_bind())
