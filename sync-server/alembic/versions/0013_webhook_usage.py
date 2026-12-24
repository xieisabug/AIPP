"""Account-wide usage survives rotation, deletion, and event cleanup."""
from alembic import op
import sqlalchemy as sa
from app.models import WebhookUsage

revision = "0013_webhook_usage"
down_revision = "0012_webhooks"
branch_labels = None
depends_on = None


def upgrade():
    db = op.get_bind()
    if "created_us" not in {col["name"] for col in sa.inspect(db).get_columns("webhook")}:
        op.add_column("webhook", sa.Column("created_us", sa.BigInteger(), nullable=False, server_default="0"))
    if db.dialect.name == "sqlite":
        op.execute("UPDATE webhook SET created_us=rowid WHERE created_us=0")
    WebhookUsage.__table__.create(db, checkfirst=True)
    op.execute("""INSERT INTO webhook_usage(id, member, hook, created)
        SELECT e.id, m.email, e.hook, e.created FROM webhook_event e
        JOIN webhook h ON h.id=e.hook JOIN member m ON m.account_id=h.account_id
        WHERE NOT EXISTS (SELECT 1 FROM webhook_usage u WHERE u.id=e.id)""")


def downgrade():
    WebhookUsage.__table__.drop(op.get_bind(), checkfirst=True)
    op.drop_column("webhook", "created_us")
