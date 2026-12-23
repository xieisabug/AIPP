"""Read-only SQLite member storage checks. Output never includes identities or payloads."""
import argparse
import json
import shutil
import sqlite3
from pathlib import Path


def inspect(db: sqlite3.Connection, audit: bool) -> dict:
    def scalar(sql: str):
        return db.execute(sql).fetchone()[0]

    db.execute("PRAGMA query_only = ON")
    db.execute("BEGIN")
    try:
        hot, alternating = db.execute("""
            WITH recent AS (
                SELECT account_id, object_type, object_id, device_id, created_at
                FROM sync_change ORDER BY seq DESC LIMIT 10000
            ), busy AS (
                SELECT COUNT(DISTINCT device_id) writers
                FROM recent WHERE created_at >= datetime('now', '-1 minute')
                GROUP BY account_id, object_type, object_id HAVING count(*) >= 45
            )
            SELECT count(*), count(*) FILTER (WHERE writers > 1) FROM busy
        """).fetchone()
        summary = {
            "accounts": scalar("SELECT count(*) FROM member"),
            "spaces": scalar("SELECT count(*) FROM encrypted_space"),
            "used_bytes": scalar("SELECT coalesce(sum(used),0) FROM encrypted_space"),
            "latest_seq": scalar("SELECT coalesce(max(seq),0) FROM sync_change"),
            "busy_objects": hot,
            "busy_multi_device_objects": alternating,
        }
        if not audit:
            return summary
        # Run only on a maintenance copy or during low traffic. The normal
        # check never scans large payloads or holds a long-lived reader.
        summary["integrity_ok"] = scalar("PRAGMA quick_check") == "ok"
        summary["foreign_key_errors"] = scalar("SELECT count(*) FROM pragma_foreign_key_check")
        summary["unsealed_rows"] = sum(scalar(
            f"SELECT count(*) FROM {table} WHERE object_type != 'sealed.v1'"
        ) for table in ("sync_object", "sync_change"))
        summary["missing_current_events"] = scalar("""
            SELECT count(*) FROM sync_object o WHERE NOT EXISTS (
                SELECT 1 FROM sync_change c
                WHERE c.account_id=o.account_id AND c.object_type=o.object_type
                AND c.object_id=o.object_id AND c.version=o.version
                AND c.payload_json IS o.payload_json AND c.deleted_at IS o.deleted_at
            )
        """)
        summary["change_payload_bytes"] = scalar("""
            SELECT coalesce(sum(length(cast(payload_json AS blob))),0) FROM sync_change
        """)
        # Count decoded AEAD bytes like the admission check, excluding tombstones.
        summary["incorrect_usage"] = scalar("""
            WITH boxes AS (
                SELECT account_id, json_extract(payload_json,'$.fields.box') AS box
                FROM sync_object WHERE deleted_at IS NULL
            ), sizes AS (
                SELECT account_id, sum(length(box)/4*3 - (length(box)-length(rtrim(box,'=')))) AS n
                FROM boxes GROUP BY account_id
            )
            SELECT count(*) FROM encrypted_space s LEFT JOIN sizes u USING(account_id)
            WHERE s.used != coalesce(u.n,0)
        """)
        return summary
    finally:
        db.rollback()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("database", type=Path, nargs="?", default=Path("/app/data/members.db"))
    parser.add_argument("--audit", action="store_true")
    args = parser.parse_args()
    path = args.database.resolve(strict=True)
    db = sqlite3.connect(path.as_uri() + "?mode=ro", uri=True, timeout=3)
    try:
        report = inspect(db, args.audit)
    finally:
        db.close()
    disk = shutil.disk_usage(path.parent)
    report["database_bytes"] = path.stat().st_size
    report["disk_free_bytes"] = disk.free
    report["disk_pressure"] = disk.free < disk.total // 10
    print(json.dumps(report, sort_keys=True))
    if not report.get("integrity_ok", True) or any(report.get(k) for k in (
        "foreign_key_errors", "unsealed_rows", "missing_current_events", "incorrect_usage"
    )):
        raise SystemExit(2)
    if report["busy_objects"] or report["disk_pressure"]:
        raise SystemExit(1)


if __name__ == "__main__":
    main()
