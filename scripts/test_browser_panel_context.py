#!/usr/bin/env python3
"""Exercise app-server model context and browser placement using the remote-agent venv."""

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

from types import SimpleNamespace
from urllib.parse import urlsplit
from urllib.request import Request, urlopen
from uuid import uuid4

from session_script_sdk import SessionScriptClient

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "remote-agent"))
from xkodr_remote_agent.host_auth import HostAuth
from xkodr_remote_agent.host_browser import HostBrowser
from xkodr_remote_agent.host_gui import HostHandler
from xkodr_remote_agent.host_gui_local import LocalHostAccess
from xkodr_remote_agent.host_session_gui import HostSessionGuis, proxy_session_gui


class ModelHandler(BaseHTTPRequestHandler):
    requests = []
    next_call = None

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
        if ModelHandler.next_call:
            events[1]["item"] = ModelHandler.next_call
            ModelHandler.next_call = None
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


def exercise(client, thread_id, home, namespace_tools):
    def turn(expected):
        start = len(ModelHandler.requests)
        client.request(
            "turn/start",
            {
                "threadId": thread_id,
                "input": [{"type": "text", "text": "Reply OK"}],
            },
        )
        while True:
            message = client.receive_message()
            if message.get("method") == "turn/completed":
                assert message["params"]["turn"]["status"] == "completed", message
                break
        request = ModelHandler.requests[start]
        text = json.dumps(request["input"])
        contexts = re.findall(
            r"<browser_panel_context>(.*?)</browser_panel_context>", text
        )
        assert contexts and expected in contexts[-1], (expected, contexts)
        assert "Execution: session host" in contexts[-1], contexts
        print(f"PASS namespace_tools={namespace_tools}: {contexts[-1]}")
        return request

    request = turn("unknown")
    assert re.search(r"<session_host>([^<]+)</session_host>", json.dumps(request))
    assert "open_on_session_host" in json.dumps(request["tools"])
    auth = HostAuth(home)
    cookie = auth.owner_session()
    guis = HostSessionGuis(home, home / "bootstrap.toml")
    browser = HostBrowser(
        SimpleNamespace(session_guis=guis, lock=threading.RLock(), sessions={})
    )
    host = SimpleNamespace(
        RequestHandlerClass=HostHandler,
        tls_config=SimpleNamespace(network_mode="internal"),
        auth=auth,
        browser=browser,
        session_guis=guis,
        workspaces=object(),
        origin_for_authority=lambda _: "https://paired",
    )
    access = LocalHostAccess(host, home)
    url = client.request("thread/webUi/open", {"threadId": thread_id})["url"]
    entry = {
        "threadId": thread_id,
        "username": auth.owner,
        "address": urlsplit(url),
        "workspaceId": "fixture",
        "projectName": "project",
    }
    guis.entries["fixture"] = entry

    def connect(server):
        # Authentication is upstream of the proxy. Use the actual upgraded session and
        # distinguish the local listener from the paired listener, not their peer IPs.
        viewer, connection = socket.socketpair()
        handler = SimpleNamespace(
            server=server,
            connection=connection,
            wfile=connection.makefile("wb"),
            headers={
                "Host": "fixture",
                "Origin": server.origin_for_authority("fixture"),
                "Upgrade": "websocket",
                "Sec-WebSocket-Key": "dGhlIHNhbXBsZSBub25jZQ==",
            },
        )
        thread = threading.Thread(
            target=proxy_session_gui,
            daemon=True,
            args=(handler, entry, "fixture", "session/fixture", cookie),
        )
        thread.start()
        viewer.settimeout(3)
        assert viewer.recv(4096).startswith(b"HTTP/1.1 101 ")

        def close():
            viewer.close()
            thread.join(3)
            assert not thread.is_alive()
            handler.wfile.close()
            connection.close()

        return close

    def open_panel():
        ModelHandler.next_call = {
            "type": "function_call",
            "call_id": str(uuid4()),
            **(
                {"namespace": "browser_panel", "name": "open_on_session_host"}
                if namespace_tools
                else {"name": "browser_panel_open_on_session_host"}
            ),
            "arguments": json.dumps(
                {"url": "http://127.0.0.1:8080/", "presentation": "background"}
            ),
        }
        turn("remote (paired device)")
        return json.dumps(ModelHandler.requests[-1]["input"])

    try:
        close_local = connect(access.server)
        turn("local (same machine)")
        close_remote = connect(host)
        turn("both local and remote")
        close_local()
        # The paired desktop can render ordinary panels, but cannot take a host-only open.
        browser.poll(
            auth.account(cookie), "", "", "", sessions=[], provider_id=str(uuid4())
        )
        assert "No native desktop is connected locally" in open_panel()
        provider, panel = str(uuid4()), str(uuid4())

        def api(action, **params):
            origin = access.server.origin
            request = Request(
                f"{origin}/api/browser/{action}",
                data=json.dumps({"providerId": provider, **params}).encode(),
                headers={
                    "Origin": origin,
                    "Cookie": f"xkodr_host={cookie}",
                    "Content-Type": "application/json",
                },
            )
            with urlopen(request, timeout=5) as response:
                return json.load(response)

        def render():
            command = api("poll", sessions=[])["command"]
            assert command["action"] == "open" and command["fallback"]
            assert command["threadId"] == thread_id
            api(
                "result",
                requestId=command["requestId"],
                threadId=thread_id,
                result={"panelId": panel},
            )

        renderer = threading.Thread(target=render, daemon=True)
        renderer.start()
        for _ in range(100):
            if browser.placement(auth.owner, {"threadId": thread_id})["result"][
                "localRenderer"
            ]:
                break
            time.sleep(0.01)
        result = open_panel()
        assert panel in result and "renderer: available" in result
        renderer.join(3)
        close_remote()
        turn("none detected")
    finally:
        access.close()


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
                            timeout=10,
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
                exercise(client, thread_id, home, namespace_tools)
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
