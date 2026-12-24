"""Pull consistent SQLite snapshots over SSH. Keep archives encrypted on the backup PC."""
import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import sqlite3
import subprocess
import sys
import tempfile
from datetime import UTC, datetime

from cryptography.hazmat.primitives.ciphers import Cipher, algorithms, modes

SERVICES = {"legacy": ("sync-server-sync-1", "aipp-sync.db"),
            "member": ("aipp-member-member-1", "members.db")}
MAGIC = b"AIPP-BACKUP-1\n"
BLOCK = 1024 * 1024
MAXIMUM = (1 << 36) - 32  # GCM single-message limit
# The source snapshot is created inside the correct volume with private
# permissions. The context manager removes it even if the SSH reader disconnects.
REMOTE = r"""
import os, sqlite3, sys, tempfile, shutil, pathlib, hashlib, json
from contextlib import closing
os.umask(0o077)
root=pathlib.Path('/app/data')
src=root/sys.argv[1]
if not src.is_file() or src.is_symlink(): raise RuntimeError('missing source')
if shutil.disk_usage(root).free < src.stat().st_size * 2 + 1024**3: raise RuntimeError('insufficient disk')
with tempfile.TemporaryDirectory(dir=root, prefix='.offsite-') as folder:
    dst=pathlib.Path(folder)/'snapshot'
    with closing(sqlite3.connect(src.as_uri()+'?mode=ro',uri=True)) as reader, closing(sqlite3.connect(dst)) as copy:
        reader.backup(copy,pages=1024,sleep=.1)
        copy.execute('pragma journal_mode=delete')
        if copy.execute('pragma quick_check').fetchall()!=[('ok',)]: raise RuntimeError('invalid source')
        info=[copy.execute('select count(*) from '+table).fetchone()[0] for table in ('sync_object','sync_change')]
    with dst.open('rb') as f:
        print(json.dumps(dict(size=dst.stat().st_size,sha256=hashlib.file_digest(f,'sha256').hexdigest(), counts=info)),flush=True)
        f.seek(0)
        shutil.copyfileobj(f,sys.stdout.buffer,1024*1024)
"""

def local_key(folder, create=False):
    import win32crypt
    path = folder/"recovery.dpapi"
    if not path.exists() and create:
        if any(folder.glob("*.aippbak")):
            raise ValueError("Existing archives require the original key")
        wrapped = win32crypt.CryptProtectData(secrets.token_bytes(32), "AIPP offsite", None, None, None, 1)
        with path.open("xb") as f:
            f.write(wrapped)
    return win32crypt.CryptUnprotectData(path.read_bytes(), None, None, None, 1)[1]


def write_archive(source, dest, key, kind):
    info = json.loads(source.readline(1024))
    if not 0 < info["size"] <= MAXIMUM:
        raise ValueError("Snapshot outside supported size")
    iv = secrets.token_bytes(12)
    info.update(service=kind, iv=iv.hex(), created=datetime.now(UTC).isoformat())
    header = MAGIC + json.dumps(info, separators=(",", ":")).encode() + b"\n"
    enc = Cipher(algorithms.AES(key), modes.GCM(iv)).encryptor()
    enc.authenticate_additional_data(header)
    dest.write(header)
    digest = hashlib.sha256()
    left = info["size"]
    while left:
        data = source.read(min(left,BLOCK))
        if not data:
            raise ValueError("Incomplete SSH snapshot")
        digest.update(data)
        dest.write(enc.update(data))
        left -= len(data)
    if source.read(1) or digest.hexdigest() != info["sha256"]:
        raise ValueError("Snapshot transfer failed")
    dest.write(enc.finalize())
    dest.write(enc.tag)
    dest.flush()
    os.fsync(dest.fileno())
    return info


def read_archive(path, key, out=None):
    with path.open("rb") as src:
        if src.readline(64) != MAGIC:
            raise ValueError("Not an AIPP backup")
        header = src.readline(2048)
        info = json.loads(header)
        pos = src.tell()
        length = src.seek(0,2) - pos - 16
        if not 0 < length <= MAXIMUM or info["size"] != length or info["service"] not in SERVICES:
            raise ValueError("Invalid backup metadata")
        src.seek(-16,2)
        dec = Cipher(algorithms.AES(key), modes.GCM(bytes.fromhex(info["iv"]), src.read(16))).decryptor()
        dec.authenticate_additional_data(MAGIC + header)
        src.seek(pos)
        digest = hashlib.sha256()
        while length:
            data = src.read(min(length,BLOCK))
            if not data:
                raise ValueError("Incomplete archive")
            length -= len(data)
            plain = dec.update(data)
            digest.update(plain)
            if out is not None:
                out.write(plain)
        dec.finalize()
        if digest.hexdigest() != info["sha256"]:
            raise ValueError("Snapshot contents changed")
        return info


def backup(folder, host, key, kind):
    if not re.fullmatch(r"[\w.]+@[\w.-]+",host):
        raise ValueError("Expected user@host")
    container, name = SERVICES[kind]
    command = ["ssh","-o","BatchMode=yes","-o","StrictHostKeyChecking=yes",
               "-o","ConnectTimeout=8","-o","ServerAliveInterval=30",host,
               "docker","exec","-i",container,"python","-B","-u","-",name]
    with tempfile.TemporaryDirectory(dir=folder) as tmp:
        archive = Path(tmp)/"incoming"
        with subprocess.Popen(command,stdin=subprocess.PIPE,stdout=subprocess.PIPE) as remote:
            remote.stdin.write(REMOTE.encode())
            remote.stdin.close()
            with archive.open("xb") as dest:
                write_archive(remote.stdout, dest, key, kind)
            if remote.wait(timeout=60):
                raise RuntimeError("Snapshot failed on source")
        info = read_archive(archive,key)
        final = folder/(kind + "-" + datetime.now(UTC).strftime("%Y%m%dT%H%M%S%fZ") + ".aippbak")
        archive.rename(final)
        print("verified",final.name,info["size"],info["counts"],flush=True)
        return final


def restore(archive, key, dest, *, drill=False):
    # Verify before writing any plaintext. Publish a new file only after
    # authenticating the second pass and checking structural invariants.
    info = read_archive(archive,key)
    dest.mkdir(mode=0o700, parents=True, exist_ok=True)
    name = SERVICES[info["service"]][1]
    with tempfile.TemporaryDirectory(dir=dest) as tmp:
        db_path = Path(tmp)/name
        with db_path.open("xb") as stream:
            if read_archive(archive,key,stream) != info:
                raise ValueError("Backup changed")
        db = sqlite3.connect(db_path)
        try:
            if db.execute("PRAGMA quick_check").fetchall() != [("ok",)] or db.execute("PRAGMA foreign_key_check").fetchone():
                raise ValueError("Invalid restored database")
            counts = [db.execute("SELECT count(*) FROM "+table).fetchone()[0]
                      for table in ("sync_object","sync_change")]
            if counts != info["counts"]:
                raise ValueError("Snapshot count mismatch")
            tables = {row[0] for row in db.execute("SELECT name FROM sqlite_master WHERE type='table'")}
            if info["service"] == "member":
                if __package__:
                    from .check_member_storage import inspect
                else:
                    from check_member_storage import inspect
                report = inspect(db,True)
                if any(report[k] for k in ("incorrect_usage","missing_current_events","unsealed_rows")):
                    raise ValueError("Member snapshot inconsistent")
                db.execute("PRAGMA query_only=OFF")
            db.execute("PRAGMA foreign_keys=ON")
            db.execute("UPDATE sync_token SET revoked_at=CURRENT_TIMESTAMP WHERE revoked_at IS NULL")
            db.execute("UPDATE sync_device SET revoked_at=CURRENT_TIMESTAMP WHERE revoked_at IS NULL")
            for table in ("member_ticket","member_device_session","space_staging","space_transition","sync_upload_part"):
                if table in tables:
                    db.execute("DELETE FROM "+table)
            # Quarantine accounts pending reconciliation of post-backup
            # erasures, membership changes and lost devices by the operator.
            if "member" in tables:
                db.execute("UPDATE member SET enabled=0")
            db.commit()
            if db.execute("SELECT count(*) FROM sync_token WHERE revoked_at IS NULL").fetchone()[0]:
                raise ValueError("Session invalidation failed")
        finally:
            db.close()
        if not drill:
            if any(dest.glob(name+"*")):
                raise FileExistsError("Use a different, empty recovery directory")
            os.link(db_path, dest/name)
        print("restore drill OK" if drill else "quarantined recovery created",info["service"],counts)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("action",choices=["backup","drill","restore","export-key"])
    parser.add_argument("--folder",type=Path,required=True)
    parser.add_argument("--host")
    parser.add_argument("--service",choices=list(SERVICES))
    parser.add_argument("--archive",type=Path)
    parser.add_argument("--destination",type=Path)
    parser.add_argument("--recovery-file",type=Path)
    parser.add_argument("--keep",type=int,default=7)
    args = parser.parse_args()
    folder = args.folder.resolve()
    if args.action == "backup":
        if not args.host or args.keep < 2 or args.recovery_file:
            parser.error("Use --host user@host and keep at least two backups")
        folder.mkdir(mode=0o700,parents=True,exist_ok=True)
        key = local_key(folder,True)
        for kind in ([args.service] if args.service else SERVICES):
            backup(folder,args.host,key,kind)
            pattern = re.compile(kind+r"-[0-9]{8}T[0-9]{12}Z\.aippbak")
            previous = sorted(p for p in folder.glob(kind+"-*.aippbak") if pattern.fullmatch(p.name))
            for old in previous[:-args.keep]:
                if old.is_file() and not old.is_symlink() and old.parent.resolve()==folder:
                    old.unlink()
        return
    key = base64.b64decode(args.recovery_file.read_bytes(),validate=True) if args.recovery_file else local_key(folder)
    if args.action == "export-key":
        if not args.destination or args.destination.resolve().is_relative_to(folder):
            parser.error("Use a separate private destination for the recovery key")
        with args.destination.open("xb") as out:
            out.write(base64.b64encode(key))
        return
    if args.action == "restore" and not (args.archive and args.destination):
        parser.error("Specify archive and new recovery directory")
    if args.archive:
        restore(args.archive,key,args.destination or folder,drill=args.action=="drill")
    else:
        for kind in ([args.service] if args.service else SERVICES):
            restore(sorted(folder.glob(kind+"-*.aippbak"))[-1],key,folder,drill=True)


if __name__ == "__main__":
    if sys.stdout is None or sys.stderr is None:
        sys.stdout = sys.stderr = (Path(__file__).parent/"last-backup.log").open("w", encoding="utf8")
    try:
        main()
    except Exception as error:
        print("Offsite operation failed:",type(error).__name__,str(error)[:200],file=sys.stderr)
        sys.exit(1)
