from __future__ import annotations

from datetime import datetime
from io import StringIO
from pathlib import Path

import pytest
import sqlalchemy as sa
from alembic import command
from alembic.config import Config

from app.models import Base, ProactiveOwner, SyncAccount


def migration_config(connection: sa.Connection) -> Config:
    config = Config()
    config.set_main_option("script_location", str(Path(__file__).resolve().parents[2] / "alembic"))
    config.attributes["connection"] = connection
    return config


@pytest.fixture
def legacy_database():
    # Execute the actual migration chain against SQLite, not metadata.create_all
    # or mocked DDL. The database is memory-only, including rollback tests.
    engine = sa.create_engine("sqlite:///:memory:")
    with engine.connect() as connection:
        connection.exec_driver_sql("PRAGMA foreign_keys=ON")
        config = migration_config(connection)
        command.upgrade(config, "0003_sync_token_expires_at")
        now = datetime(2026, 11, 11, 1, 2, 3).isoformat(" ")
        for account_id in ("x", "y"):
            connection.execute(sa.text(
                "INSERT INTO sync_account (id, created_at) VALUES (:id, :now)"
            ), {"id": account_id, "now": now})
        for device_id, revoked_at in (("active", None), ("revoked", now)):
            connection.execute(sa.text(
                "INSERT INTO sync_device "
                "(id, account_id, name, created_at, last_seen_at, revoked_at) "
                "VALUES (:id, 'x', :name, :now, :now, :revoked)"
            ), {"id": device_id, "name": f"Original {device_id}", "now": now, "revoked": revoked_at})
        connection.execute(sa.text(
            "INSERT INTO sync_token "
            "(id, account_id, name, token_hash, created_at, revoked_at, expires_at) "
            "VALUES ('token', 'x', 'Existing token', :hash, :now, NULL, NULL)"
        ), {"hash": "a" * 64, "now": now})
        connection.execute(sa.text(
            "INSERT INTO sync_object "
            "(account_id, object_type, object_id, version, payload_hash, deleted_at, "
            "updated_at, updated_by_device_id) "
            "VALUES ('x', 'conversation', 'deleted', 1, :hash, :now, :now, 'active')"
        ), {"hash": "b" * 64, "now": now})
        connection.execute(sa.text(
            "INSERT INTO sync_change "
            "(account_id, event_id, object_type, object_id, operation, version, "
            "deleted_at, device_id, created_at) "
            "VALUES ('x', 'delete-event', 'conversation', 'deleted', 'delete', 1, :now, 'active', :now)"
        ), {"now": now})
        connection.commit()
        yield connection, config
    engine.dispose()


def device_rows(connection):
    return connection.execute(sa.text("SELECT * FROM sync_device ORDER BY account_id, id")).all()


def test_device_migration_preserves_rows_and_supports_account_scoped_ids(legacy_database):
    connection, config = legacy_database
    original_rows = device_rows(connection)
    other_rows = {
        table: connection.exec_driver_sql(f"SELECT * FROM {table}").all()
        for table in ("sync_account", "sync_token", "sync_object", "sync_change")
    }
    command.upgrade(config, "head")

    assert device_rows(connection) == original_rows
    for table, rows in other_rows.items():
        assert connection.exec_driver_sql(f"SELECT * FROM {table}").all() == rows
    inspector = sa.inspect(connection)
    assert inspector.get_pk_constraint("sync_device")["constrained_columns"] == ["account_id", "id"]
    assert inspector.get_unique_constraints("sync_device") == []
    foreign_key = inspector.get_foreign_keys("sync_device")[0]
    assert foreign_key["constrained_columns"] == ["account_id"]
    assert foreign_key["referred_table"] == "sync_account"
    assert foreign_key["options"]["ondelete"] == "CASCADE"
    assert connection.exec_driver_sql("PRAGMA foreign_key_check").all() == []

    connection.execute(sa.text(
        "INSERT INTO sync_device SELECT id, 'y', 'Device in Y', created_at, NULL, NULL "
        "FROM sync_device WHERE account_id = 'x' AND id = 'active'"
    ))
    connection.commit()
    with pytest.raises(sa.exc.IntegrityError):
        with connection.begin_nested():
            connection.execute(sa.text(
                "INSERT INTO sync_device SELECT * FROM sync_device WHERE account_id = 'y'"
            ))
    with pytest.raises(sa.exc.IntegrityError):
        with connection.begin_nested():
            connection.execute(sa.text(
                "INSERT INTO sync_device SELECT id, 'missing', name, created_at, NULL, NULL "
                "FROM sync_device WHERE account_id = 'y'"
            ))
    command.upgrade(config, "head")
    assert len(device_rows(connection)) == 3
    # Cascades still work without deleting the other account's registration.
    connection.execute(sa.text("DELETE FROM sync_account WHERE id = 'y'"))
    assert device_rows(connection) == original_rows


def test_device_migration_downgrade_preserves_rows_when_ids_are_unique(legacy_database):
    connection, config = legacy_database
    original_rows = device_rows(connection)
    command.upgrade(config, "head")
    command.downgrade(config, "0003_sync_token_expires_at")
    assert device_rows(connection) == original_rows
    assert sa.inspect(connection).get_pk_constraint("sync_device")["constrained_columns"] == ["id"]
    command.upgrade(config, "head")
    assert device_rows(connection) == original_rows


def test_device_migration_downgrade_refuses_to_discard_duplicate_ids(legacy_database):
    connection, config = legacy_database
    command.upgrade(config, "head")
    connection.execute(sa.text(
        "INSERT INTO sync_device SELECT id, 'y', name, created_at, last_seen_at, revoked_at "
        "FROM sync_device WHERE account_id = 'x'"
    ))
    connection.commit()
    original_rows = device_rows(connection)
    connection.execute(sa.text(
        "INSERT INTO vault_refresh_claim "
        "(account_id, object_id, version, claim_id, device_id, created_at) "
        "VALUES ('x', 'credential', 1, 'refresh', 'active', '2026-11-11 01:02:03')"
    ))
    connection.commit()
    claims = connection.exec_driver_sql("SELECT * FROM vault_refresh_claim").all()
    with pytest.raises(RuntimeError, match="registered in multiple accounts"):
        command.downgrade(config, "0003_sync_token_expires_at")
    assert device_rows(connection) == original_rows
    assert sa.inspect(connection).get_pk_constraint("sync_device")["constrained_columns"] == ["account_id", "id"]
    assert connection.execute(sa.text("SELECT version_num FROM alembic_version")).scalar_one() == "0005_merge_device_vault"
    assert connection.exec_driver_sql("SELECT * FROM vault_refresh_claim").all() == claims


@pytest.mark.parametrize("source", [
    "0003_sync_token_expires_at",
    "0004_sync_device_account_key",
    "0004_vault_refresh_claim",
    "heads",
])
def test_device_migration_merges_both_deployed_branches(legacy_database, source):
    connection, config = legacy_database
    # Upgrade from the common base, either already-published branch, or both
    # branch revisions. Never renumber migrations an installation may have run.
    if source == "heads":
        command.upgrade(config, "0004_sync_device_account_key")
        command.upgrade(config, "0004_vault_refresh_claim")
    else:
        command.upgrade(config, source)
    if source in ("0004_sync_device_account_key", "heads"):
        connection.execute(sa.text(
            "INSERT INTO sync_device SELECT id, 'y', name, created_at, last_seen_at, revoked_at "
            "FROM sync_device WHERE account_id = 'x'"
        ))
    claims = []
    if sa.inspect(connection).has_table("vault_refresh_claim"):
        connection.execute(sa.text(
            "INSERT INTO vault_refresh_claim "
            "(account_id, object_id, version, claim_id, device_id, created_at) "
            "VALUES ('x', 'credential', 1, 'refresh', 'active', '2026-11-11 01:02:03')"
        ))
        claims = connection.exec_driver_sql("SELECT * FROM vault_refresh_claim").all()
    connection.commit()
    original_devices = device_rows(connection)
    command.upgrade(config, "head")
    assert device_rows(connection) == original_devices
    assert connection.exec_driver_sql("SELECT * FROM vault_refresh_claim").all() == claims
    assert connection.execute(sa.text("SELECT version_num FROM alembic_version")).scalar_one() == "0014_webhook_queue"
    assert sa.inspect(connection).has_table("webhook")
    assert sa.inspect(connection).has_table("webhook_event")
    assert sa.inspect(connection).has_table("webhook_usage")
    assert sa.inspect(connection).has_table("sync_upload_part")
    assert sa.inspect(connection).has_table("encrypted_space")
    assert sa.inspect(connection).get_pk_constraint("sync_device")["constrained_columns"] == ["account_id", "id"]


def test_device_migration_matches_fresh_metadata():
    engine = sa.create_engine("sqlite:///:memory:")
    with engine.connect() as connection:
        command.upgrade(migration_config(connection), "head")
        migrated = sa.inspect(connection).get_pk_constraint("sync_device")
    engine.dispose()
    engine = sa.create_engine("sqlite:///:memory:")
    Base.metadata.create_all(engine)
    assert sa.inspect(engine).get_pk_constraint("sync_device") == migrated
    engine.dispose()


def test_proactive_owner_upgrade_preserves_a_row_created_before_the_revision():
    engine = sa.create_engine("sqlite:///:memory:")
    with engine.connect() as connection:
        config = migration_config(connection)
        command.upgrade(config, "0006_provider_settings")
        # Match startup on a database still stamped at 0006.
        Base.metadata.create_all(connection)
        connection.execute(SyncAccount.__table__.insert().values(
            id="account", created_at=datetime(2026, 11, 22),
        ))
        connection.execute(ProactiveOwner.__table__.insert().values(
            account_id="account", device_id="existing-scheduler",
        ))
        connection.commit()

        command.upgrade(config, "head")

        assert connection.execute(sa.select(ProactiveOwner.device_id)).scalar_one() == "existing-scheduler"
        assert connection.exec_driver_sql("SELECT version_num FROM alembic_version").scalar_one() == "0014_webhook_queue"
    engine.dispose()


def test_proactive_owner_migration_can_emit_offline_sql():
    output = StringIO()
    config = Config(output_buffer=output)
    config.set_main_option("script_location", str(Path(__file__).resolve().parents[2] / "alembic"))
    command.upgrade(config, "0006_provider_settings:0007_proactive_owner", sql=True)
    assert "CREATE TABLE proactive_owner" in output.getvalue()


def test_webhook_usage_upgrade_retains_existing_inbox_and_debits(legacy_database):
    connection, config = legacy_database
    command.upgrade(config, "0012_webhooks")
    # Emulate a database created with the original 0012 metadata.
    if "created_us" in {c["name"] for c in sa.inspect(connection).get_columns("webhook")}:
        connection.exec_driver_sql("ALTER TABLE webhook DROP COLUMN created_us")
    connection.exec_driver_sql("""INSERT INTO member(email,account_id,password,enabled,expires,created)
        VALUES('test@example.org','x','synthetic',1,0,1)""")
    connection.exec_driver_sql("""INSERT INTO webhook(id,account_id,device,assistant,secret,enabled)
        VALUES('one','x','active','a',X'00',1),('two','x','active','b',X'00',1)""")
    connection.exec_driver_sql("""INSERT INTO webhook_event(id,hook,delivery,digest,created,status,payload)
        VALUES ('evt','one','id','digest',100,'queued',X'1234')""")
    connection.commit()
    command.upgrade(config, "head")
    assert connection.exec_driver_sql("SELECT id FROM webhook ORDER BY created_us").scalars().all() == ["one", "two"]
    assert connection.exec_driver_sql("SELECT hex(payload) FROM webhook_event").scalar_one() == "1234"
    assert connection.exec_driver_sql("SELECT member, hook, created FROM webhook_usage").one() == (
        "test@example.org", "one", 100)


def test_webhook_queue_upgrade_preserves_same_second_arrival_order(legacy_database):
    connection, config = legacy_database
    command.upgrade(config, "head")
    command.downgrade(config, "0013_webhook_usage")
    connection.exec_driver_sql("""INSERT INTO webhook(id,account_id,device,assistant,secret,enabled)
        VALUES('one','x','active','a',X'00',1)""")
    connection.exec_driver_sql("""INSERT INTO webhook_event(id,hook,delivery,digest,created,status,payload)
        VALUES ('z','one','1','d',100,'queued',X'11'),('a','one','2','d',100,'queued',X'22')""")
    connection.commit()
    command.upgrade(config, "head")
    assert connection.exec_driver_sql(
        "SELECT id, status, hex(payload) FROM webhook_event ORDER BY queue_seq"
    ).all() == [("z", "queued", "11"), ("a", "queued", "22")]
