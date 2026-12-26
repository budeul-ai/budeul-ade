"""Local Responses SSE double exercising StoneTread's real provider and MCP client."""

import json
import subprocess
from http.server import BaseHTTPRequestHandler, HTTPServer
from threading import Thread


def frame(event):
    return f"event: {event['type']}\ndata: {json.dumps(event)}\n\n"


def answer(step, tool, arguments):
    if tool:
        item = {
            "type": "function_call",
            "id": f"fc_{step}",
            "call_id": f"call_{step}",
            "name": "ade__" + tool,
            "arguments": json.dumps(arguments),
        }
        event = {
            "type": "response.output_item.added",
            "sequence_number": 1,
            "output_index": 0,
            "item": item,
        }
    else:
        item = {
            "type": "message",
            "id": f"msg_{step}",
            "role": "assistant",
            "status": "completed",
            "content": [{"type": "output_text", "text": arguments, "annotations": []}],
        }
        event = {
            "type": "response.output_text.delta",
            "item_id": item["id"],
            "content_index": 0,
            "sequence_number": 1,
            "output_index": 0,
            "delta": arguments,
        }
    complete = {
        "type": "response.completed",
        "sequence_number": 2,
        "response": {
            "object": "response",
            "id": f"resp_{step}",
            "created_at": 123,
            "model": "gpt-6.1-terra",
            "status": "completed",
            "output": [item],
        },
    }
    return (frame(event) + frame(complete)).encode()


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *unused):
        pass

    def do_POST(self):
        assert self.path == "/v1/responses"
        assert self.headers.get("Authorization") == "Bearer local-fixture"
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        assert request["model"] == "gpt-6.1-terra" and request["stream"] and not request["store"]
        assert not request["parallel_tool_calls"]
        available = {tool["name"] for tool in request["tools"]}
        assert "ade__turn_start" in available and "ade__turn_cancel" not in available
        outputs = [
            item["output"] for item in request["input"] if item["type"] == "function_call_output"
        ]
        step = len(outputs)
        assert step == self.server.steps
        result = json.loads(outputs[-1]) if outputs else {}
        assert "error" not in result, result.get("error")
        if step == 0:
            tool, args = "workspace_capabilities", {}
        elif step == 1:
            assert result["access"] == "edit"
            tool, args = "session_open", {"request_id": "trial", "label": "Responses fixture"}
        elif step == 2:
            self.server.sid = result["session_id"]
            tool, args = (
                "turn_start",
                {
                    "session_id": self.server.sid,
                    "request_id": "fix",
                    "prompt": "ADE fixture: update retry.json. Use Read, remember the original timeoutMs privately, "
                    "and Edit timeoutMs to 2500 and attempts to 3. Preserve marker. Reply only UPDATED.",
                },
            )
        elif result.get("status") in ("queued", "running"):
            tool, args = (
                "turn_read",
                {
                    "session_id": self.server.sid,
                    "request_id": result["request_id"],
                    "view": "status",
                    "wait_ms": 5000,
                },
            )
        elif result.get("request_id") == "fix":
            assert result["status"] == "succeeded" and any(
                a["kind"] == "patch" for a in result["artifacts"]
            )
            tool, args = (
                "turn_start",
                {
                    "session_id": self.server.sid,
                    "request_id": "recall",
                    "prompt": "ADE fixture: recall the original timeoutMs you remembered. No tools. Reply only with the integer.",
                },
            )
        elif result.get("request_id") == "recall":
            assert result["status"] == "succeeded"
            if "answer_chunk" not in result:
                tool, args = (
                    "turn_read",
                    {"session_id": self.server.sid, "request_id": "recall", "view": "answer"},
                )
            else:
                self.server.answer = result["answer_chunk"].strip()
                tool, args = "session_close", {"session_id": self.server.sid}
        else:
            assert result["status"] == "closed"
            tool, args = None, self.server.answer
        self.server.steps += 1
        body = answer(step, tool, args)
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def exercise(example, env):
    assert "OPENAI_API_KEY" not in env
    with HTTPServer(("127.0.0.1", 0), Handler) as server:
        server.steps = 0
        thread = Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            result = subprocess.run(
                [example, "--responses-fixture"],
                env=dict(env, ADE_FIXTURE_PORT=str(server.server_port)),
                check=True,
                timeout=240,
                text=True,
                stdout=subprocess.PIPE,
            )
            assert server.steps >= 9
            return result.stdout
        finally:
            server.shutdown()
            thread.join()
