#!/usr/bin/env python3
"""Initialize one local test workspace or rotate its short-lived tool capability."""
import argparse
import fcntl
import hashlib
import json
import os
from pathlib import Path
import secrets
import shutil
import subprocess
import time
import uuid


def private(path, data):
    pending = path.with_name(f".{path.name}.{secrets.token_hex(6)}")
    with pending.open("x", encoding="utf-8") as file:
        file.write(data)
        file.flush()
        os.fsync(file.fileno())
    os.replace(pending, path)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="action", required=True)
    init = sub.add_parser("init")
    init.add_argument("root", type=Path)
    init.add_argument("launcher", type=Path)
    init.add_argument("--ephemeral-port", action="store_true", help="let the OS pick a free loopback port")
    local = sub.add_parser("local",help="create an owner-managed persistent assignment without granting external clients")
    local.add_argument("root",type=Path)
    local.add_argument("launcher",type=Path)
    local.add_argument("--ephemeral-port",action="store_true")
    renew = sub.add_parser("renew")
    renew.add_argument("root", type=Path)
    args = parser.parse_args()
    if os.geteuid() == 0:
        parser.error("run under the unprivileged service account")
    os.umask(0o077)
    root = args.root.resolve()
    lease = root / "lease.json"
    if args.action in ("init","local"):
        launcher = args.launcher.resolve(strict=True)
        if not launcher.is_file() or not os.access(launcher, os.X_OK):
            parser.error("provide an executable launcher")
        root.mkdir()
        for name in ("data", "work", "homes"):
            (root / name).mkdir()
        binding = {"workspace_id": str(uuid.uuid4()), "generation": 1}
        config = {
            **binding, "listen": "127.0.0.1:0" if args.ephemeral_port else "127.0.0.1:7823", "workspace": str(root / "work"),
            "state_dir": str(root / "data"), "runner_home": str(root / "homes"),
            "claude_path": str(launcher), "lease_file": str(lease),
            "tools": "read", "timeout_seconds": 600,
        }
        if args.action=="local":
            del config["lease_file"]
            config["access"]="local"
        private(root / "config.json", json.dumps(config, indent=2) + "\n")
        if args.action=="local":
            print("Created a persistent local workspace. External access is closed by default.")
            return
        epoch = 1
    else:
        if root.stat().st_uid != os.geteuid() or root.stat().st_mode & 0o077:
            parser.error("workspace root needs owner-only permissions")
        # Keep the demo's final rename in order across concurrent helper invocations.
        with (root / ".demo-rotate.lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            current = json.loads(lease.read_text(encoding="utf-8"))
            # Preserve the demo helper's rotating-token behavior. All writers share
            # the operator command's stale checks, revocation handling and lock.
            binary = shutil.which("budeul-ade") or Path(__file__).resolve().parents[1] / "target/debug/budeul-ade"
            pending = root / f"client.{current['worker_epoch'] + 1}.token"
            expected = [str(current[k]) for k in ("workspace_id", "generation", "worker_epoch", "expires_at")]
            subprocess.run([binary, "lease", "handoff", "--config", root / "config.json",
                            "--expect", *expected, "--until", str(int(time.time()) + 900),
                            "--token-out", pending], check=True, stdout=subprocess.DEVNULL)
            os.replace(pending, root / "client.token")
        print("Rotated the 15-minute capability in client.token.")
        return
    token = secrets.token_urlsafe(32)
    grant = {**binding, "worker_epoch": epoch, "expires_at": int(time.time()) + 900,
             "token_sha256": hashlib.sha256(token.encode()).hexdigest()}
    private(root / "client.token", token + "\n")
    private(lease, json.dumps(grant, indent=2) + "\n")
    print("Issued a 15-minute capability in client.token. Do not print or commit this file.")


if __name__ == "__main__":
    main()
