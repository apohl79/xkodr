#!/usr/bin/env python3
"""Windows transport smoke test, driven from a POSIX host through Wine.

usage: windows_smoke.py WORKDIR
WORKDIR must hold xkodr.exe, py/ (Windows CPython), remote-agent.pyz, home/ and repo/
(a git repo). Runs the Windows app-server and the Windows adapter under Wine against
the localhost fake model; checks that the adapter's Winsock Unix-socket transport works.
"""

import json
import os
import subprocess
import sys
import threading
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
work = Path(sys.argv[1]).resolve()


def win(path):
    return "Z:" + str(path).replace("/", "\\")


env = {**os.environ, "WINEDEBUG": "-all", "XKODR_HOME": win(work / "home"), "FAKE_KEY": "x"}
procs = []
failed = []


def check(name, ok, detail=""):
    print(("PASS " if ok else "FAIL ") + name + ("" if ok else f"  [{detail}]"))
    if not ok:
        failed.append(name)


port_file = work / "port"
port_file.unlink(missing_ok=True)
procs.append(subprocess.Popen([sys.executable, str(HERE / "fake_model.py"), "--port-file", str(port_file),
                               "--log", str(work / "model.jsonl")]))
while not port_file.exists() or not port_file.read_text():
    time.sleep(0.05)
(work / "home" / "config.toml").write_text(f'''model = "fake-model"
model_provider = "fake"
approval_policy = "never"
sandbox_mode = "workspace-write"
[model_providers.fake]
name = "fake"
base_url = "http://127.0.0.1:{port_file.read_text()}/v1"
env_key = "FAKE_KEY"
wire_api = "responses"
supports_websockets = false
[projects.'{win(work / "repo")}']
trust_level = "trusted"
''')
sock = work / "home" / "app-server-control" / "app-server-control.sock"
sock.unlink(missing_ok=True)
procs.append(subprocess.Popen(["wine", str(work / "xkodr.exe"), "app-server", "--listen", "unix://"],
                              env=env, stderr=open(work / "server.log", "w")))
for _ in range(300):
    if sock.exists():
        break
    time.sleep(0.1)
check("Windows app-server listening on a Unix socket", sock.exists())


class Acp:
    def __init__(self):
        self.p = subprocess.Popen(
            ["wine", str(work / "py" / "python.exe"), str(work / "remote-agent.pyz"), "acp",
             "--socket", win(sock), "--model", "fake-model", "--model-provider", "fake"],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=open(work / "acp.err", "a"),
            text=True, env=env)
        procs.append(self.p)
        self.msgs, self.cond, self.n = [], threading.Condition(), 0
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self):
        for line in self.p.stdout:
            message = json.loads(line)
            if message.get("method") == "session/request_permission":
                answer = {"jsonrpc": "2.0", "id": message["id"],
                          "result": {"outcome": {"outcome": "selected", "optionId": "allow-once"}}}
                self.p.stdin.write(json.dumps(answer) + "\n")
                self.p.stdin.flush()
            with self.cond:
                self.msgs.append(message)
                self.cond.notify_all()

    def call(self, method, params, timeout=90):
        self.n += 1
        rid = self.n
        self.p.stdin.write(json.dumps({"jsonrpc": "2.0", "id": rid, "method": method, "params": params}) + "\n")
        self.p.stdin.flush()
        with self.cond:
            self.cond.wait_for(lambda: any(m.get("id") == rid for m in self.msgs), timeout)
            return next((m for m in self.msgs if m.get("id") == rid), {"error": "timeout"})

    def updates(self):
        return [m["params"]["update"]["sessionUpdate"] for m in self.msgs if m.get("method") == "session/update"]


cwd = win(work / "repo")
mcp = [{"name": "mcptest", "command": win(work / "py" / "python.exe"),
        "args": [win(HERE / "mcp_echo_server.py")], "env": []}]
a = Acp()
init = a.call("initialize", {"protocolVersion": 1})
check("initialize over the Windows adapter", "result" in init, str(init))
new = a.call("session/new", {"cwd": cwd, "mcpServers": mcp})
check("session/new through the Winsock socket", "result" in new, str(new)[:300])
sid = new.get("result", {}).get("sessionId")
r = a.call("session/prompt", {"sessionId": sid, "prompt": [{"type": "text", "text": "ACP_CALL_MCP windows"}]})
check("prompt with MCP tool call", r.get("result", {}).get("stopReason") == "end_turn"
      and "tool_call_update" in a.updates(), str(r)[:300])
a.p.stdin.close()
a.p.wait(15)
b = Acp()
b.call("initialize", {"protocolVersion": 1})
ld = b.call("session/load", {"sessionId": sid, "cwd": cwd, "mcpServers": mcp})
check("fresh Windows adapter loads the session", "result" in ld and "user_message_chunk" in b.updates(), str(ld)[:300])
r = b.call("session/prompt", {"sessionId": sid, "prompt": [{"type": "text", "text": "continue"}]})
check("fresh adapter continues the thread", r.get("result", {}).get("stopReason") == "end_turn", str(r)[:300])
for p in procs:
    p.kill()
subprocess.run(["pkill", "-f", "xkodr.exe"])
print(f"{'FAILED' if failed else 'ok'}: thread {sid}")
sys.exit(1 if failed else 0)
