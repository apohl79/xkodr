#!/usr/bin/env python3
"""Check live extension reapproval on macOS/Linux with a built xkodr CLI."""

import argparse
from contextlib import ExitStack
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import shlex
import socket
import subprocess
import sys
from tempfile import TemporaryDirectory
import threading
import time

from session_script_sdk import SessionScriptClient, WebSocketTransport
from test_session_script_responses_mock import final_response


SCRIPTS = Path(__file__).resolve().parent
EXTENSION_ID = "session-script-e2e:signal"
INTERACTION = "item/extensionInteraction/request"


class Model(BaseHTTPRequestHandler):
    def do_POST(self):  # noqa: N802
        assert self.path == "/v1/responses"
        self.rfile.read(int(self.headers["content-length"]))
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        for event in final_response():
            self.wfile.write(f"data: {json.dumps(event)}\n\n".encode())


def receive(client, predicate):
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        message = client.receive_message()
        if predicate(message):
            return message
    raise AssertionError("expected app-server message did not arrive")


def is_resolved(message, request):
    return (
        message.get("method") == "serverRequest/resolved"
        and message["params"]["requestId"] == request["id"]
    )


def respond(client, request, action):
    params = request["params"]
    response = {
        key: params[key]
        for key in ("extensionId", "interactionId", "continuation", "stateRevision")
    }
    response.update(
        outcome="accepted",
        action={"id": action},
        values={"api-token": "fixture"} if action == "save-setup" else {},
    )
    client.send_result(request["id"], response)


def prepare_fixture(root, home, model_port):
    plugin = home / "plugins/cache/local-test/session-script-e2e/local"
    entrypoint = plugin / "extensions/bridge"
    entrypoint.parent.mkdir(parents=True)
    log = root / "extension.jsonl"
    argv = [
        sys.executable,
        str(SCRIPTS / "session_extension_test_entrypoint.py"),
        "--log",
        str(log),
    ]
    entrypoint.write_text(f"#!/bin/sh\nexec {shlex.join(argv)}\n")
    entrypoint.chmod(0o700)

    declaration = {
        "name": "session-script-e2e",
        "version": "1.0.0",
        "extensions": [
            {
                "id": "signal",
                "entrypoint": "./extensions/bridge",
                "commands": [{"name": "signal", "description": "Lifecycle fixture"}],
                "requestedCapabilities": ["session.observe", "userInput.send"],
            }
        ],
    }
    # Keep writes outside the watched cache so resume triggers the refresh.
    manifest = root / "manifest.json"
    manifest.write_text(json.dumps(declaration))
    cached_manifest = plugin / ".xkodr-plugin/plugin.json"
    cached_manifest.parent.mkdir()
    cached_manifest.symlink_to(manifest)

    catalog = json.loads(
        (SCRIPTS.parent / "xkodr-rs/models-manager/models.json").read_text()
    )
    model = catalog["models"][0]
    model["prefer_websockets"] = False
    catalog_path = root / "models.json"
    catalog_path.write_text(json.dumps(catalog))
    (home / "auth.json").write_text('{"auth_mode":"apikey","OPENAI_API_KEY":"fixture"}')
    (home / "config.toml").write_text(
        f'model = "{model["slug"]}"\n'
        f'model_catalog_json = "{catalog_path}"\n'
        "auto_session_name = false\n"
        f'openai_base_url = "http://127.0.0.1:{model_port}/v1"\n'
        "[features]\nplugins = true\n"
        '[plugins."session-script-e2e@local-test"]\nenabled = true\n'
    )
    return manifest, declaration, log


def wait_for_registration(log, count):
    for _ in range(100):
        if log.exists():
            registered = [
                event
                for event in map(json.loads, log.read_text().splitlines())
                if event["event"] == "persistentRegistered"
            ]
            if len(registered) == count:
                return registered[-1]["pid"]
        time.sleep(0.05)
    raise AssertionError(f"expected {count} extension registrations")


def exercise(endpoint, manifest, declaration, log, scenario):
    with ExitStack() as stack:

        def connect(timeout):
            transport = WebSocketTransport(endpoint, timeout)
            client = SessionScriptClient(transport)
            stack.callback(client.close)
            client.initialize(
                "extension-reapproval-test", "Extension reapproval test", "1"
            )
            return client, transport

        owner, transport = connect(8)
        thread = owner.request("thread/start", {"cwd": str(manifest.parent)})["thread"]
        args = {"threadId": thread["id"]}
        enable = args | {
            "extensionId": EXTENSION_ID,
            "command": "signal",
            "arguments": ["on"],
        }

        interaction_ids = set()

        def new_interaction(message):
            return (
                message.get("method") == INTERACTION
                and message["id"] not in interaction_ids
            )

        def finish_setup():
            respond(owner, receive(owner, new_interaction), "save-setup")
            receive(
                owner,
                lambda message: (
                    message.get("method") == "sessionExtension/message"
                    and message["params"]["message"] == "signal extension configured"
                ),
            )

        respond(owner, receive(owner, new_interaction), "approve-always")
        finish_setup()
        owner.request("sessionExtension/command/invoke", enable)
        old_pid = wait_for_registration(log, 1)

        def update(version, rpc_id):
            declaration["version"] = version
            manifest.write_text(json.dumps(declaration))
            transport.send_json(
                {
                    "id": rpc_id,
                    "method": "thread/resume",
                    "params": args | {"excludeTurns": True},
                }
            )

        update("1.0.1", 10)
        approval = receive(owner, new_interaction)
        interaction_ids.add(approval["id"])
        assert approval["params"]["extensionId"] == "session-extension-approval"
        try:
            os.kill(old_pid, 0)
        except ProcessLookupError:
            pass
        else:
            raise AssertionError("old bridge is still running during reapproval")

        probe, _ = connect(3)
        assert (
            probe.request("thread/read", args | {"includeTurns": False})["thread"]["id"]
            == thread["id"]
        )
        assert not probe.request("sessionExtension/list", args)["commands"]
        turn = probe.request(
            "turn/start",
            args | {"input": [{"type": "text", "text": "While approval is pending"}]},
        )["turn"]

        def completed_turn(message):
            assert not is_resolved(message, approval), "turn canceled reapproval"
            return (
                message.get("method") == "turn/completed"
                and message["params"]["turn"]["id"] == turn["id"]
            )

        completed = receive(owner, completed_turn)
        assert completed["params"]["turn"]["status"] == "completed", completed

        if scenario == "approve":
            respond(owner, approval, "approve-always")
            finish_setup()
            probe.request("sessionExtension/command/invoke", enable)
            wait_for_registration(log, 2)
        else:
            stale = approval
            if scenario == "supersede":
                for rpc_id, version in enumerate(("1.0.2", "1.0.1"), 11):
                    prior = approval
                    update(version, rpc_id)
                    first = receive(
                        owner,
                        lambda message: (
                            is_resolved(message, prior) or new_interaction(message)
                        ),
                    )
                    if new_interaction(first):
                        approval = first
                        receive(owner, lambda message: is_resolved(message, prior))
                    else:
                        approval = receive(owner, new_interaction)
                    interaction_ids.add(approval["id"])
                    assert (
                        approval["params"]["requestId"] != prior["params"]["requestId"]
                    )
                assert approval["params"]["requestId"] != stale["params"]["requestId"]
            respond(owner, approval, "deny")
            receive(owner, lambda message: is_resolved(message, approval))
            if scenario == "supersede":
                respond(owner, stale, "approve-always")
            owner.request("config/read", {})
            output = (manifest.parent / "app-server.log").read_text()
            assert (
                f"could not find callback for Integer({approval['id']})" not in output
            )
            assert (
                f"could not notify callback for Integer({approval['id']})" not in output
            )
            if scenario == "supersede":
                assert f"could not find callback for Integer({stale['id']})" in output
            assert not probe.request("sessionExtension/list", args)["commands"]
        print(f"PASS: {scenario} — read and turn completed during reapproval")


def run(binary, scenario):
    with (
        TemporaryDirectory(prefix="xkodr-approval-") as directory,
        ThreadingHTTPServer(("127.0.0.1", 0), Model) as model,
    ):
        root = Path(directory)
        home = root / "home"
        fixture = prepare_fixture(root, home, model.server_port)
        threading.Thread(target=model.serve_forever, daemon=True).start()
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            endpoint = f"ws://127.0.0.1:{sock.getsockname()[1]}"
        with (
            (root / "app-server.log").open("w+") as output,
            subprocess.Popen(
                [binary, "app-server", "--listen", endpoint],
                cwd=root,
                stdout=output,
                stderr=output,
                env={
                    **os.environ,
                    "HOME": str(root),
                    "XKODR_HOME": str(home),
                    "XEDOC_HOME": str(home),
                    "OPENAI_API_KEY": "fixture",
                    "RUST_LOG": "warn",
                },
            ) as process,
        ):
            try:
                for _ in range(100):
                    try:
                        WebSocketTransport(endpoint, 1).close()
                        break
                    except ConnectionRefusedError:
                        time.sleep(0.1)
                exercise(endpoint, *fixture, scenario)
            except BaseException:
                output.seek(0)
                print(output.read()[-4000:], file=sys.stderr)
                raise
            finally:
                process.terminate()
                try:
                    process.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    process.kill()
                model.shutdown()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=lambda path: Path(path).resolve())
    parser.add_argument("scenario", choices=("approve", "deny", "supersede"))
    options = parser.parse_args()
    run(options.binary, options.scenario)
