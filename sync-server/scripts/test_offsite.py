"""Exercise the standalone recovery tool without SSH, real credentials or DPAPI."""
from contextlib import closing
import hashlib
import io
import json
from pathlib import Path
import secrets
import sqlite3
import tempfile
import unittest

from cryptography.exceptions import InvalidTag

if __package__:
    from . import offsite
else:
    import offsite


class RecoveryTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.key = secrets.token_bytes(32)
        self.archive = self.root / "test.aippbak"
        self.dest = self.root / "isolated"
        self.source = self.root / "source.db"
        with closing(sqlite3.connect(self.source)) as db:
            db.executescript("""
                CREATE TABLE sync_object (payload TEXT);
                INSERT INTO sync_object VALUES ('synthetic-private-test-string');
                CREATE TABLE sync_change (seq INTEGER);
                INSERT INTO sync_change VALUES (1);
                CREATE TABLE sync_device (revoked_at TEXT);
                INSERT INTO sync_device VALUES (NULL);
                CREATE TABLE sync_token (revoked_at TEXT);
                INSERT INTO sync_token VALUES (NULL);
                CREATE TABLE member (enabled INTEGER);
                INSERT INTO member VALUES (1);
                CREATE TABLE member_ticket (id INTEGER);
                INSERT INTO member_ticket VALUES (1);
                CREATE TABLE space_transition (id INTEGER);
                INSERT INTO space_transition VALUES (1);
            """)
        raw = self.source.read_bytes()
        header = dict(size=len(raw), sha256=hashlib.sha256(raw).hexdigest(), counts=[1, 1])
        self.stream = json.dumps(header).encode() + b"\n" + raw
        with self.archive.open("xb") as dest:
            offsite.write_archive(io.BytesIO(self.stream), dest, self.key, "legacy")

    def test_quarantine_and_no_overwrite(self):
        self.assertNotIn(b"synthetic-private-test-string", self.archive.read_bytes())
        offsite.restore(self.archive, self.key, self.dest, drill=True)
        self.assertFalse(list(self.dest.iterdir()))
        offsite.restore(self.archive, self.key, self.dest)
        with closing(sqlite3.connect(self.dest / "aipp-sync.db")) as db:
            for table in ("sync_device", "sync_token"):
                self.assertIsNotNone(db.execute("SELECT revoked_at FROM " + table).fetchone()[0])
            self.assertEqual(db.execute("SELECT enabled FROM member").fetchone(), (0,))
            for table in ("member_ticket", "space_transition"):
                self.assertIsNone(db.execute("SELECT * FROM " + table).fetchone())
        with closing(sqlite3.connect(self.source)) as db:
            self.assertEqual(db.execute("SELECT revoked_at FROM sync_token").fetchone(), (None,))
        with self.assertRaises(FileExistsError):
            offsite.restore(self.archive, self.key, self.dest)

    def test_corrupt_archive_or_wrong_key_publishes_nothing(self):
        with self.assertRaises(InvalidTag):
            offsite.restore(self.archive, secrets.token_bytes(32), self.dest)
        raw = bytearray(self.archive.read_bytes())
        raw[-20] ^= 1
        self.archive.write_bytes(raw)
        with self.assertRaises(InvalidTag):
            offsite.restore(self.archive, self.key, self.dest)
        self.assertFalse(self.dest.exists())

    def test_interrupted_transfer(self):
        with self.assertRaisesRegex(ValueError, "Incomplete"):
            with (self.root / "incomplete").open("xb") as dest:
                offsite.write_archive(io.BytesIO(self.stream[:-1]), dest, self.key, "legacy")


if __name__ == "__main__":
    unittest.main()
