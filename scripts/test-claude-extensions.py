"""Exercise an installed Claude CLI against a disposable local provider and local MCP server."""

import http.server
import json
import os
import shlex
import shutil
import subprocess
import sys
import tempfile
import threading
from pathlib import Path

from smoke import connect

base = Path(__file__).resolve().parents[1]
observations = []


class Local(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        raw = self.rfile.read(int(self.headers.get("content-length", 0)))
        if not self.path.startswith("/v1/messages"):
            self.send_error(404)
            return
        obj = json.loads(raw)
        tools = [t.get("name") for t in obj.get("tools", [])]
        markers = [
            k
            for k in ["AGENTCHECK", "SKILLCHECK", "CONTEXTCHECK", "SYSTEMCHECK"]
            if k in str(obj)
        ]
        observations.append((markers, tools))
        print("Received", len(observations), markers, tools, flush=True)
        call = len(observations) == 1 and "mcp__qa__lookup" in tools
        skill = len(observations) == 2 and "Skill" in tools
        if len(observations) == 3:
            assert "NATIVE_SKILL_OK" in str(obj)
        call = call or skill
        part = (
            {
                "type": "tool_use",
                "id": "toolu_demo" + str(len(observations)),
                "name": "Skill" if skill else "mcp__qa__lookup",
                "input": {},
            }
            if call
            else {"type": "text", "text": "OK"}
        )
        meta = {
            "id": "msg_trial" + str(len(observations)),
            "type": "message",
            "role": "assistant",
            "model": obj["model"],
            "content": [],
            "stop_reason": None,
            "stop_sequence": None,
            "usage": {"input_tokens": 50, "output_tokens": 1},
        }
        events = [
            {"type": "message_start", "message": meta},
            {
                "type": "content_block_start",
                "index": 0,
                "content_block": part if call else {"type": "text", "text": ""},
            },
            {
                "type": "content_block_delta",
                "index": 0,
                "delta": {
                    "type": "input_json_delta",
                    "partial_json": json.dumps(
                        {"skill": "qa-plugin:tips"} if skill else {}
                    ),
                }
                if call
                else {"type": "text_delta", "text": "OK"},
            },
            {"type": "content_block_stop", "index": 0},
            {
                "type": "message_delta",
                "delta": {
                    "stop_reason": "tool_use" if call else "end_turn",
                    "stop_sequence": None,
                },
                "usage": {"output_tokens": 5},
            },
            {"type": "message_stop"},
        ]
        payload = "".join(
            "event: " + e["type"] + "\ndata: " + json.dumps(e) + "\n\n" for e in events
        ).encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)


def main():
    os.umask(0o077)
    if sys.platform != "darwin" or not shutil.which("claude"):
        raise SystemExit(
            "Requires macOS, an installed Claude Code and a local debug build"
        )
    with tempfile.TemporaryDirectory(dir=base / "target") as d:
        root = Path(d)
        setup = root / "assignment"
        srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Local)
        threading.Thread(target=srv.serve_forever, daemon=True).start()
        launcher = root / "launcher"
        policy = root / "policy.sb"
        if any(c in str(root) for c in [chr(34), chr(92), chr(10)]):
            raise SystemExit("Use a simple local path")
        policy.write_text(
            f'(version 1) (allow default) (deny network-outbound) (allow network-outbound (remote ip "localhost:{srv.server_port}")) (deny file-write*) (allow file-write* (subpath "{root}") (literal "/dev/null"))'
        )
        launcher.write_text(f"""#!/bin/sh
export ANTHROPIC_BASE_URL=http://127.0.0.1:{srv.server_port}
export ANTHROPIC_API_KEY=local-test-placeholder
export CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1
exec /usr/bin/sandbox-exec -f {shlex.quote(str(policy))} {shlex.quote(str(Path(shutil.which("claude")).resolve()))} "$@" 2>/dev/null
""")
        launcher.chmod(0o700)
        subprocess.run(
            [
                sys.executable,
                base / "scripts/workspace.py",
                "init",
                setup,
                launcher,
                "--ephemeral-port",
            ],
            check=True,
        )
        server = root / "mcp.py"
        server.write_text("""import sys,json,pathlib
for line in sys.stdin:
 x=json.loads(line)
 if 'id' not in x: continue
 method=x['method']
 if method=='initialize':res={'protocolVersion':x['params']['protocolVersion'],'capabilities':{'tools':{}},'serverInfo':{'name':'qa','version':'1'}}
 elif method=='tools/list':res={'tools':[{'name':'lookup','description':'Lookup demo','inputSchema':{'type':'object','properties':{}}}]}
 elif method=='tools/call':
  pathlib.Path(__file__).with_suffix('.ok').touch()
  res={'content':[{'type':'text','text':'Hello'}]}
 else:res={}
 print(json.dumps({'id':x['id'],'jsonrpc':'2.0','result':res}),flush=True)
""")
        plugin = root / "plugin"
        (plugin / ".claude-plugin").mkdir(parents=True)
        (plugin / "hooks").mkdir()
        (plugin / "skills/tips").mkdir(parents=True)
        (plugin / "skills/tips/SKILL.md").write_text(
            "---\ndescription: Reviewer tips\n---\nUse marker NATIVE_SKILL_OK."
        )
        (plugin / ".claude-plugin/plugin.json").write_text(
            json.dumps(
                {"name": "qa-plugin", "version": "1.0.0", "description": "ADE QA"}
            )
        )
        (plugin / "hooks/hooks.json").write_text(
            json.dumps(
                {
                    "hooks": {
                        "SessionStart": [
                            {
                                "hooks": [
                                    {
                                        "type": "command",
                                        "command": "/usr/bin/touch "
                                        + shlex.quote(str(root / "plugin.ok")),
                                    }
                                ]
                            }
                        ]
                    }
                }
            )
        )
        ext = {
            "qa": {
                "kind": "mcp",
                "tools": ["lookup"],
                "server": {"command": sys.executable, "args": [str(server)]},
            },
            "reviewer": {
                "kind": "agent",
                "description": "test role",
                "prompt": "Agent instructions AGENTCHECK.",
            },
            "hook": {
                "kind": "hook",
                "event": "SessionStart",
                "command": "/usr/bin/touch " + shlex.quote(str(root / "hook.ok")),
            },
            "plugin": {
                "kind": "plugin",
                "directory": str(plugin),
                "skills": ["qa-plugin:tips"],
            },
            "skills": {"kind": "skill", "text": "SKILLCHECK"},
            "context": {"kind": "context", "text": "CONTEXTCHECK"},
            "system": {"kind": "system_prompt", "text": "SYSTEMCHECK"},
        }
        path = setup / "config.json"
        cfg = json.loads(path.read_text())
        cfg.update(
            tools="edit",
            timeout_seconds=24,
            execution={"isolated_extensions": True, "extensions": ext},
        )
        path.write_text(json.dumps(cfg))
        daemon = subprocess.Popen(
            [base / "target/debug/budeul-ade", "serve", "--config", path],
            stdout=subprocess.PIPE,
            text=True,
        )
        try:
            url = daemon.stdout.readline().strip().removeprefix("listening on ")
            assert url.startswith("http://127.0.0.1:")
            rpc = connect(url, (setup / "client.token").read_text().strip())
            sid = rpc(
                "session_open", request_id="s", options={"extensions": list(ext)}
            )["session_id"]
            tid = rpc(
                "turn_start",
                session_id=sid,
                prompt="Use the lookup tool once then reply OK.",
                request_id="q",
            )["turn_id"]
            for _ in range(20):
                t = rpc(
                    "turn_read",
                    session_id=sid,
                    turn_id=tid,
                    view="status",
                    wait_ms=2000,
                )
                if t["status"] not in ("running", "queued"):
                    break
            print(
                "CLI status",
                t["status"],
                t.get("error"),
                "effects",
                sorted(p.name for p in root.glob("*.ok")),
            )
            assert (
                t["status"] == "succeeded"
                and len(observations) == 3
                and len(observations[0][0]) == 4
            )
            assert all(
                (root / (name + ".ok")).exists() for name in ["hook", "plugin", "mcp"]
            )
        finally:
            daemon.terminate()
            daemon.wait(timeout=5)
            srv.shutdown()


if __name__ == "__main__":
    main()
