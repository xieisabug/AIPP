"""Preserve Webhook arrival order independently of second-resolution timestamps."""
from alembic import op
import sqlalchemy as sa

revision = "0014_webhook_queue"
down_revision = "0013_webhook_usage"
branch_labels = None
depends_on = None


def upgrade():
    db = op.get_bind()
    # On fresh installs 0012 creates the table from current metadata.
    if "queue_seq" not in {col["name"] for col in sa.inspect(db).get_columns("webhook_event")}:
        op.add_column("webhook_event", sa.Column("queue_seq", sa.BigInteger(), nullable=False, server_default="0"))
    if db.dialect.name == "sqlite":
        op.execute("UPDATE webhook_event SET queue_seq=rowid WHERE queue_seq=0")
    else:
        # Legacy rows have no more precise timestamp. Keep the former tie-break.
        op.execute("""WITH ranked AS (
            SELECT id, row_number() OVER (ORDER BY created, id) AS seq FROM webhook_event
        ) UPDATE webhook_event SET queue_seq=ranked.seq FROM ranked
          WHERE webhook_event.id=ranked.id AND webhook_event.queue_seq=0""")
    index = "ix_webhook_event_queue_seq"
    if index not in {idx["name"] for idx in sa.inspect(db).get_indexes("webhook_event")}:
        op.create_index(index, "webhook_event", ["queue_seq"])


def downgrade():
    op.drop_index("ix_webhook_event_queue_seq", table_name="webhook_event")
    op.drop_column("webhook_event", "queue_seq")
