#!/usr/bin/env python3
"""Exercise browser guidance and session host context through the app-server API."""

import argparse
import json
import os
from pathlib import Path
import re
import socket
import subprocess
import sys
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from session_script_sdk import SessionScriptClient


class ModelHandler(BaseHTTPRequestHandler):
    requests = []

    def do_POST(self):
        self.requests.append(
            json.loads(self.rfile.read(int(self.headers["content-length"])))
        )
        events = [
            {"type": "response.created", "response": {"id": "fixture-response"}},
            {
                "type": "response.output_item.done",
                "item": {
                    "type": "message",
                    "role": "assistant",
                    "id": "fixture-message",
                    "status": "completed",
                    "content": [{"type": "output_text", "text": "OK"}],
                },
            },
            {
                "type": "response.completed",
                "response": {
                    "id": "fixture-response",
                    "usage": {
                        "input_tokens": 1,
                        "output_tokens": 1,
                        "total_tokens": 2,
                    },
                },
            },
        ]
        body = b"".join(
            f"event: {event['type']}\ndata: {json.dumps(event)}\n\n".encode()
            for event in events
        )
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *args):
        pass


def verify(binary, namespace_tools):
    ModelHandler.requests = []
    mock = ThreadingHTTPServer(("127.0.0.1", 0), ModelHandler)
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    with tempfile.TemporaryDirectory(prefix="xkodr-browser-context-") as directory:
        home = Path(directory)
        (home / "config.toml").write_text(f"""model = "mock-model"
model_provider = "fixture"
approval_policy = "never"
sandbox_mode = "read-only"
auto_session_name = false
[model_providers.fixture]
name = "Fixture"
base_url = "http://127.0.0.1:{mock.server_port}/v1"
wire_api = "responses"
request_max_retries = 0
stream_max_retries = 0
requires_openai_auth = false
supports_websockets = false
namespace_tools = {str(namespace_tools).lower()}
""")
        with socket.socket() as reservation:
            reservation.bind(("127.0.0.1", 0))
            port = reservation.getsockname()[1]
        env = {**os.environ, "XKODR_HOME": str(home), "XEDOC_HOME": str(home)}
        with (home / "server.log").open("w+") as log:
            process = subprocess.Popen(
                [str(binary), "app-server", "--listen", f"ws://127.0.0.1:{port}"],
                env=env,
                stdout=log,
                stderr=subprocess.STDOUT,
            )
            try:
                for _ in range(200):
                    try:
                        client = SessionScriptClient.connect_websocket(
                            f"ws://127.0.0.1:{port}",
                            timeout=3,
                        )
                        break
                    except OSError:
                        if process.poll() is not None:
                            raise RuntimeError(
                                "app-server exited before accepting connections"
                            )
                        time.sleep(0.1)
                else:
                    raise RuntimeError("app-server did not start")
                client.initialize(
                    "browser_context_fixture", "Browser context fixture", "1.0"
                )
                thread_id = client.request(
                    "thread/start", {"cwd": str(home), "ephemeral": True}
                )["thread"]["id"]
                client.request(
                    "turn/start",
                    {
                        "threadId": thread_id,
                        "input": [
                            {"type": "text", "text": "Reply OK"},
                        ],
                    },
                )
                for _ in range(200):
                    if ModelHandler.requests:
                        break
                    time.sleep(0.1)
                if not ModelHandler.requests:
                    raise RuntimeError("model request was not received")
                request = json.dumps(ModelHandler.requests[0])
                host = re.search(r"<session_host>([^<]+)</session_host>", request)
                assert host, "session host missing from model context"
                assert "Localhost addresses resolve on the desktop" in request, (
                    "browser guidance missing"
                )
                print(
                    f"PASS namespace_tools={namespace_tools}: session host {host.group(1)} and browser guidance"
                )
            except Exception:
                log.flush()
                print((home / "server.log").read_text(), file=sys.stderr)
                raise
            finally:
                process.terminate()
                process.wait(timeout=15)
                mock.shutdown()
                mock.server_close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "binary", type=Path, help="Xkodr binary built from the current changes"
    )
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    verify(binary, True)
    verify(binary, False)


if __name__ == "__main__":
    main()
