"""Resumable encrypted uploads. Existing changes and objects are unchanged."""
from alembic import op
from app.models import UploadPart

revision = "0011_upload_parts"
down_revision = "0010_space_transition"
branch_labels = None
depends_on = None


def upgrade():
    UploadPart.__table__.create(op.get_bind(), checkfirst=True)


def downgrade():
    UploadPart.__table__.drop(op.get_bind(), checkfirst=True)
