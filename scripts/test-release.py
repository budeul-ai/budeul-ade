#!/usr/bin/env python3
"""Offline checks for the release gate and publishing lifecycle. No GitHub credentials required."""

import os
import subprocess
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
STUB = r"""#!/usr/bin/env python3
import json, os, shutil, sys
from pathlib import Path

args = sys.argv[1:]
server = Path(os.environ["STUB"])
flag = server / ".draft"
if args[0] == "api":
    print(os.getenv("POINTS_AT", "a"*40))
    sys.exit()
assert args[0] == "release"
action = args[1]
with (server / ".history").open("a") as history:
    history.write(action + "\n")
if action == "view":
    if not flag.exists():
        sys.exit(1)
    print(json.dumps({"isDraft":flag.read_text()=="yes",
        "assets":[{"name":p.name,"size":p.stat().st_size} for p in server.iterdir() if not p.name.startswith(".")]}))
elif action == "create":
    assert "--draft" in args and "--verify-tag" in args
    assert not flag.exists()
    flag.write_text("yes")
elif action == "upload":
    for path in args[3:]:
        if not path.startswith("--"):
            shutil.copyfile(path, server/path)
elif action == "download":
    name = args[args.index("--pattern")+1]
    dest = Path(args[args.index("--dir")+1]) / name
    shutil.copyfile(server/name,dest)
    if os.getenv("CORRUPT"):
        dest.write_bytes(b"incomplete")
elif action == "edit":
    assert flag.read_text()=="yes" and "--draft=false" in args
    flag.write_text("no")
else:
    raise SystemExit(2)
"""


def check_macos_slices(root):
    # Run on Linux as well as the stock macOS shell. Each file holds the
    # exact architecture list that the lipo fixture should return.
    stub = root / "lipo"
    stub.write_text('#!/bin/sh\n[ "$1" = "-archs" ] || exit 2\ncat "$2"\n')
    stub.chmod(0o700)
    app, daemon = root / "app binary", root / "daemon"
    env = {"PATH": f"{root}:{os.environ['PATH']}"}

    def verify(ok):
        result = subprocess.run(
            [HERE / "verify-macos-slices.sh", app, daemon], env=env, capture_output=True
        )
        assert (result.returncode == 0) == ok, result.stderr

    app.write_text("arm64 x86_64\n")
    daemon.write_text("x86_64 arm64\n")
    verify(True)
    for target in (app, daemon):
        for archs in ("arm64", "x86_64", "arm64e x86_64", "arm64 x86_64h", ""):
            target.write_text(archs)
            verify(False)
        target.write_text("arm64 x86_64\n")
    daemon.unlink()
    verify(False)


def main():
    version = subprocess.check_output(["python3", HERE / "release-version.py"], text=True).strip()
    tag = "v" + version
    subprocess.run(["python3", HERE / "release-version.py", tag], check=True)
    bad = subprocess.run(
        ["python3", HERE / "release-version.py", tag + "-other"], stderr=subprocess.DEVNULL, check=False
    )
    assert bad.returncode != 0
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        check_macos_slices(root)
        server = root / "remote"
        server.mkdir()
        stub = root / "gh"
        stub.write_text(STUB)
        stub.chmod(0o700)
        files = [
            f"budeul-ade-{version}-{platform}"
            for platform in ("linux-aarch64", "linux-x86_64", "macos-universal.dmg")
        ]
        draft = server / ".draft"
        history = server / ".history"

        def publish(*, ok=True, **variables):
            env = {
                "PATH": f"{root}:{os.environ['PATH']}",
                "STUB": str(server),
                "RELEASE_COMMIT": "a" * 40,
                "GH_REPO": "offline/test",
                "GH_TOKEN": "not-a-credential",
            }
            result = subprocess.run(
                [HERE / "publish-release.sh", tag],
                cwd=root,
                env={**env, **variables},
                capture_output=True,
                text=True,
                check=False,
            )
            assert (result.returncode == 0) == ok, result.stderr

        publish(ok=False)
        for name in files:
            (root / name).write_text(name)
        publish(DRY_RUN="1")
        publish(ok=False, POINTS_AT="b" * 40)
        assert not history.exists()
        publish(ok=False, CORRUPT="yes")
        assert draft.read_text() == "yes"
        publish()
        assert draft.read_text() == "no"
        history.write_text("")
        (root / files[0]).write_text("newer build")
        publish()
        assert "upload" not in history.read_text() and "edit" not in history.read_text()
        (server / files[1]).unlink()
        publish(ok=False)
        for name in [*files, "SHA256SUMS"]:
            (server / name).unlink(missing_ok=True)
        publish()
        assert (server / files[0]).read_text() == "newer build"
        print(
            "Release tests passed: dry run, moved tag, draft recovery, verification, existing release"
        )


if __name__ == "__main__":
    main()
