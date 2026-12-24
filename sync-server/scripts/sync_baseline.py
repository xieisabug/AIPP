"""Run a two-device AIPP sync baseline, isolated locally unless --public is explicit."""
import argparse
from collections import Counter
import contextlib
import json
import os
from pathlib import Path
import queue
import re
import socket
import subprocess
import sys
import threading
import time
import uuid
from datetime import datetime, timezone

ROOT = Path(__file__).resolve().parents[2]
SERVER = ROOT / "sync-server"
TEST = "sync::convergence_tests::public_baseline_tests::test_sync_baseline_roundtrip"
OFFICIAL = "https://aipp.xiejingyang.com"


def build():
    cmd = ["cargo", "test", "--lib", "--locked", "--manifest-path", "src-tauri/Cargo.toml",
           "--no-run", "--message-format=json-render-diagnostics"]
    result = subprocess.run(cmd, cwd=ROOT, check=True, stdout=subprocess.PIPE)
    executables = []
    for line in result.stdout.splitlines():
        obj = json.loads(line)
        if obj.get("executable") and obj.get("profile", {}).get("test"):
            executables.append(Path(obj["executable"]))
    if len(executables) != 1:
        raise RuntimeError("expected one AIPP lib test executable")
    return executables[0]


@contextlib.contextmanager
def local_service():
    import uvicorn
    sys.path.insert(0, str(SERVER))
    from app.config import Settings
    from app.factory import create_app
    from baseline_fixture import fixture
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        url = f"http://127.0.0.1:{sock.getsockname()[1]}"
        settings = Settings(_env_file=None, database_url="sqlite:///:memory:", base_url=url,
                            members=True, public_registration=False, bootstrap_token=None,
                            resend_key=None, mail_from=None,
                            free_bytes=2_000_000_000, free_devices=3)
        server = uvicorn.Server(uvicorn.Config(create_app(settings), log_level="error", access_log=False))
        worker = threading.Thread(target=server.run, kwargs={"sockets": [sock]}, daemon=True)
        worker.start()
        try:
            for _ in range(200):
                if server.started:
                    break
                time.sleep(0.05)
            else:
                raise RuntimeError("local server startup failed")
            yield url, fixture
        finally:
            server.should_exit = True
            worker.join(10)


def operator(host, container):
    if not re.fullmatch(r"[a-zA-Z0-9_][a-zA-Z0-9_@.-]*", host):
        raise ValueError("invalid SSH destination")
    if not re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9_.-]*", container):
        raise ValueError("invalid container")

    def run(action, run_id):
        if action not in ("invite", "cleanup") or not re.fullmatch(r"[a-f0-9]{32}", run_id):
            raise ValueError("invalid fixture operation")
        command = ["ssh", "-T", "-o", "BatchMode=yes", "-o", "StrictHostKeyChecking=yes",
                   "-o", "ClearAllForwardings=yes", "-o", "ConnectTimeout=10", host,
                   f"docker exec -i {container} python -B - {action} {run_id}"]
        script = Path(__file__).with_name("baseline_fixture.py").read_bytes()
        result = subprocess.run(command, input=script, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                                timeout=180, check=True)
        value = result.stdout.decode().strip()
        valid = value == "clean" if action == "cleanup" else re.fullmatch(r"[A-Za-z0-9_-]{43}", value)
        if not valid:
            raise RuntimeError("unexpected fixture response")
        return value
    return run


def execute(binary, config, timeout, record):
    env = dict(os.environ, AIPP_SYNC_BASELINE="1", RUST_BACKTRACE="0")
    cmd = [str(binary), "--ignored", "--exact", TEST, "--nocapture", "--test-threads=1"]
    # Pass the invitation only over stdin. Forward just the structured measurement lines.
    with subprocess.Popen(cmd, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          stderr=subprocess.STDOUT) as process:
        output = queue.Queue()

        def read():
            for line in process.stdout:
                output.put(line)
            output.put(None)

        threading.Thread(target=read, daemon=True).start()
        deadline = time.monotonic() + timeout
        try:
            process.stdin.write(json.dumps(config).encode())
            process.stdin.close()
            while True:
                line = output.get(timeout=max(0, deadline - time.monotonic()))
                if line is None:
                    return process.wait(timeout=5)
                _, marker, message = line.partition(b"AIPP_P0 ")
                if marker:
                    record(json.loads(message))
        except (queue.Empty, subprocess.TimeoutExpired):
            record({"stage": "failed", "reason": "run deadline exceeded"})
            return 124
        finally:
            if process.poll() is None:
                process.kill()
                process.wait()


def summarize(events):
    attempts = [r for r in events if "attempt" in r]
    failures = Counter()
    for event in attempts:
        if "error" in event:
            failures[event["error"]] += 1
        elif not 200 <= event["status"] < 300:
            failures[f'HTTP {event["status"]}'] += 1
    summary = {
        "completed_attempts": len(attempts),
        "cf_responses": sum(bool(r.get("cf_ray")) for r in attempts),
        "retries_by_stage": dict(Counter(r["stage"] for r in attempts if r["attempt"] > 1)),
        "failures": dict(failures),
        "confirmed": max((r["objects"] for r in events if r["stage"] == "confirmed"), default=0),
        "restored": max((r["objects"] for r in events if r["stage"] == "restored"), default=0),
    }
    for stage in ("push", "pull", "replay", "chunk_push", "chunk_pull", "chunk_status"):
        calls = [r for r in events if r["stage"] == stage]
        if not calls:
            continue
        values = sorted(r["ms"] for r in calls)
        summary[stage] = {
            "attempts": len(calls), "retries": sum(r["attempt"] > 1 for r in calls),
            "p50_ms": values[(len(values) - 1) // 2], "p95_ms": values[(len(values) * 95 - 1) // 100],
            "response_bytes": sum(r.get("response_bytes", 0) for r in calls),
        }
    sizes = [r["request_bytes"] for r in events if r["stage"] == "sending"]
    sizes.extend(r["request_bytes"] for r in events if r["stage"] == "chunk_push" and r["attempt"] == 1)
    summary["push_request_bytes"] = sum(sizes)
    summary["compressed"] = sum(r.get("compressed", 0) for r in events if r["stage"] == "sending")
    summary["pull_response_bytes"] = sum(r.get("response_bytes", 0) for r in events
                                          if r["stage"] in ("pull", "chunk_pull"))
    summary["max_page_bytes"] = max((r["response_bytes"] for r in events
                                     if r["stage"] == "pull" and "response_bytes" in r), default=0)
    summary["largest_push_bytes"] = max(sizes, default=0)
    return summary


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--public", action="store_true", help="use the official HTTPS endpoint")
    parser.add_argument("--operator-ssh", help="operator account for invitation and cleanup only")
    parser.add_argument("--container", default="aipp-member-member-1")
    parser.add_argument("--cleanup", help="clean up an interrupted public run by its run ID")
    parser.add_argument("--size-mb", type=int, choices=[1, 10, 50, 100, 950, 1000], default=10)
    parser.add_argument("--single", action="store_true", help="one large synthetic message")
    parser.add_argument("--one-conversation", action="store_true", help="stress one long history")
    parser.add_argument("--replay-ack", action="store_true")
    parser.add_argument("--interrupt-parts", action="store_true", help="simulate interruption after first upload and download parts")
    parser.add_argument("--deadline", type=int, default=3600, help="overall seconds after setup")
    parser.add_argument("--binary", type=Path, help="pre-built AIPP lib test executable")
    parser.add_argument("--report-dir", type=Path, default=ROOT / "tmp" / "sync-baseline")
    args = parser.parse_args()
    if args.public != bool(args.operator_ssh) or (args.cleanup and not args.public):
        parser.error("public runs require both --public and --operator-ssh")
    if args.deadline < 1 or (args.single and args.size_mb > 100):
        parser.error("invalid deadline or single-message size")
    if args.public:
        fixture = operator(args.operator_ssh, args.container)
        if args.cleanup:
            print(fixture("cleanup", args.cleanup))
            return 0
        service = contextlib.nullcontext((OFFICIAL, fixture))
    else:
        service = local_service()

    binary = args.binary.resolve() if args.binary else build()
    names = subprocess.check_output([str(binary), "--ignored", "--list", "--exact", TEST])
    if TEST.encode() not in names:
        raise RuntimeError("baseline test unavailable")
    run_id = uuid.uuid4().hex
    args.report_dir.mkdir(parents=True, exist_ok=True)
    report = args.report_dir / f"{run_id}.jsonl"
    print(f"Report: {report}", flush=True)
    events = []
    with service as (url, fixture), report.open("x", encoding="utf-8") as log:
        def record(event):
            events.append(event)
            event["utc"] = datetime.now(timezone.utc).isoformat()
            line = json.dumps(event, ensure_ascii=False)
            print(line, file=log, flush=True)
            if (event["stage"] in ("started", "prepared", "failed", "verified", "cleanup", "summary")
                    or event.get("error") or event.get("status", 200) >= 400
                    or event.get("objects", 1) % 1000 == 0):
                print(line, flush=True)

        record({"stage": "started", "url": url, "run": run_id, "size_mb": args.size_mb,
                "single": args.single, "one_conversation": args.one_conversation,
                "replay_ack": args.replay_ack, "interrupt_parts": args.interrupt_parts, "deadline": args.deadline})
        try:
            config = {"url": url, "email": f"sync-p0-{run_id}@example.invalid",
                      "invite": fixture("invite", run_id), "size_mb": args.size_mb,
                      "single": args.single, "one_conversation": args.one_conversation,
                      "replay_ack": args.replay_ack, "interrupt_parts": args.interrupt_parts}
            result = execute(binary, config, args.deadline, record)
            if result and not any(e["stage"] == "failed" for e in events):
                record({"stage": "failed", "reason": "test process exited", "exit_code": result})
        finally:
            try:
                fixture("cleanup", run_id)
            except Exception:
                record({"stage": "cleanup", "ok": False, "run": run_id})
                raise
            record({"stage": "cleanup", "ok": True})
        passed = result == 0 and any(e["stage"] == "verified" for e in events)
        if args.interrupt_parts and passed:
            for direction in ("upload_start", "download_start"):
                if not any(e["stage"] == direction and e["offset"] == 4 * 1024 * 1024 for e in events):
                    record({"stage": "failed", "reason": f"{direction} did not resume from first part"})
                    passed = False
        record({"stage": "summary", "passed": passed, "exit_code": result, **summarize(events)})
        return 0 if passed else 1


if __name__ == "__main__":
    sys.exit(main())
