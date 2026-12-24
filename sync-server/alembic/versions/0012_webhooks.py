"""Encrypted Butler webhook inbox."""
from alembic import op
from app.models import Webhook, WebhookEvent

revision = "0012_webhooks"
down_revision = "0011_upload_parts"
branch_labels = None
depends_on = None


def upgrade():
    for table in (Webhook, WebhookEvent):
        table.__table__.create(op.get_bind(), checkfirst=True)


def downgrade():
    for table in (WebhookEvent, Webhook):
        table.__table__.drop(op.get_bind(), checkfirst=True)
