"""Durable verified transitions; stage only opaque objects."""
from alembic import op
from sqlalchemy import select
from app.models import SpaceTransition, StagedObject, FormerGeneration

revision = "0010_space_transition"
down_revision = "0009_archived_space"
branch_labels = None
depends_on = None
tables = (SpaceTransition, StagedObject, FormerGeneration)


def upgrade():
    for model in tables:
        model.__table__.create(op.get_bind(), checkfirst=True)


def downgrade():
    conn = op.get_bind()
    if any(conn.execute(select(m.__table__).limit(1)).first() for m in tables):
        raise RuntimeError("Cannot discard active jobs or prior generations")
    for model in reversed(tables):
        model.__table__.drop(conn)
