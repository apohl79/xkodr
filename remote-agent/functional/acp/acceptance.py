#!/usr/bin/env python3
"""End-to-end ACP acceptance against an isolated shared app-server and fake model.

usage: acceptance.py XKODR_BINARY ACP_PAYLOAD_PYZ WORKDIR
Starts its own app-server (isolated XKODR_HOME) and a localhost fake model; never
touches an existing server, credentials or a real model.
"""

import json
import os
import queue
import subprocess
import sys
import threading
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
binary, pyz, work = sys.argv[1], sys.argv[2], Path(sys.argv[3]).resolve()
sys.path.insert(0, pyz)
from xkodr_remote_agent.acp.appserver import AppServerClient  # noqa: E402

work.mkdir(parents=True, exist_ok=True)
home, repo = work / "home", work / "repo"
home.mkdir(exist_ok=True)
repo.mkdir(exist_ok=True)
subprocess.run(["git", "init", "-q", str(repo)], check=True)
env = {**os.environ, "XKODR_HOME": str(home), "FAKE_KEY": "not-a-secret"}
procs = []


def spawn(*cmd, **kw):
    p = subprocess.Popen(cmd, env=env, **kw)
    procs.append(p)
    return p


results = []


def check(name, condition, detail=""):
    results.append((name, bool(condition)))
    print(("PASS " if condition else "FAIL ") + name + (f"  [{detail}]" if detail and not condition else ""))


# ---- fixtures --------------------------------------------------------------
port_file, model_log = work / "port", work / "model.jsonl"
spawn(sys.executable, str(HERE / "fake_model.py"), "--port-file", str(port_file), "--log", str(model_log))
while not port_file.exists() or not port_file.read_text():
    time.sleep(0.05)
port = port_file.read_text()
(home / "config.toml").write_text(f'''model = "fake-model"
model_provider = "fake"
approval_policy = "never"
sandbox_mode = "read-only"
[model_providers.fake]
name = "fake"
base_url = "http://127.0.0.1:{port}/v1"
env_key = "FAKE_KEY"
wire_api = "responses"
supports_websockets = false
[projects."{repo}"]
trust_level = "trusted"
''')
sock = work / "s.sock"
spawn(binary, "app-server", "--listen", f"unix://{sock}", stdout=subprocess.DEVNULL, stderr=open(work / "server.log", "w"))
for _ in range(200):
    if sock.exists():
        break
    time.sleep(0.1)
check("isolated shared app-server listening", sock.exists())


class AcpClient:
    def __init__(self, *flags):
        self.proc = subprocess.Popen(
            [sys.executable, pyz, "acp", "--socket", str(sock), *flags],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=open(work / "acp.err", "a"),
            text=True, env=env)
        procs.append(self.proc)
        self.updates, self.inbox, self.next_id = [], {}, 1
        self.permission_handler = lambda req: {"outcome": {"outcome": "selected", "optionId": "allow-once"}}
        self.cond = threading.Condition()
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self):
        for line in self.proc.stdout:
            m = json.loads(line)
            with self.cond:
                if m.get("method") == "session/update":
                    self.updates.append(m["params"]["update"])
                elif m.get("method") == "session/request_permission":
                    self._write({"id": m["id"], "result": self.permission_handler(m["params"])})
                elif "id" in m:
                    self.inbox[m["id"]] = m
                self.cond.notify_all()

    def _write(self, m):
        self.proc.stdin.write(json.dumps({"jsonrpc": "2.0", **m}) + "\n")
        self.proc.stdin.flush()

    def send(self, method, params):
        rid = self.next_id
        self.next_id += 1
        self._write({"id": rid, "method": method, "params": params})
        return rid

    def wait(self, rid, timeout=60):
        with self.cond:
            self.cond.wait_for(lambda: rid in self.inbox, timeout)
            return self.inbox.get(rid, {"error": {"message": "timeout"}})

    def call(self, method, params, timeout=60):
        return self.wait(self.send(method, params), timeout)

    def wait_update(self, pred, timeout=30):
        with self.cond:
            return self.cond.wait_for(lambda: any(pred(u) for u in self.updates), timeout)

    def close(self):
        self.proc.stdin.close()
        self.proc.wait(10)


flags = ["--model", "fake-model", "--model-provider", "fake",
         "--ask-for-approval", "never", "--sandbox", "workspace-write"]
mcp = [{"name": "mcptest", "command": sys.executable, "args": [str(HERE / "mcp_echo_server.py")], "env": []}]

# ---- ACP client 1: new session, MCP tool call, cancel ----------------------
c1 = AcpClient(*flags)
init = c1.call("initialize", {"protocolVersion": 1, "clientCapabilities": {"plan": {}}})["result"]
caps = init["agentCapabilities"]
check("initialize: loadSession + http MCP + identity",
      caps["loadSession"] and caps["mcpCapabilities"]["http"]
      and caps["_meta"]["xkodr/sessionIdentity"]["transport"] == "shared-app-server")
new = c1.call("session/new", {"cwd": str(repo), "mcpServers": mcp})
check("session/new succeeds", "result" in new, str(new))
sid = new["result"]["sessionId"]
meta = new["result"]["_meta"]
check("sessionId is native thread id", meta["xkodr/nativeThread"]["threadId"] == sid)
check("authority reflects --sandbox/--ask-for-approval flags",
      meta["xkodr/authority"]["approvalPolicy"] == "never"
      and meta["xkodr/authority"]["sandbox"].get("type") == "workspaceWrite", str(meta["xkodr/authority"]))
model_option = next(o for o in new["result"]["configOptions"] if o["id"] == "model")
route = json.loads(model_option["currentValue"])
check("configOptions expose the selected model/provider pair",
      route == ["fake", "fake-model"]
      and any(json.loads(option["value"]) == route for option in model_option["options"]),
      str(model_option))
selected = c1.call("session/set_config_option", {
    "sessionId": sid, "configId": "model", "value": model_option["currentValue"]})
check("selecting a model route preserves its provider", "result" in selected, str(selected))
bad_route = c1.call("session/set_config_option", {
    "sessionId": sid, "configId": "model",
    "value": json.dumps(["openai", "fake-model"], separators=(",", ":"))})
check("model/provider cross-pair is rejected with a route-specific error",
      "error" in bad_route and "model/provider route" in bad_route["error"]["message"],
      str(bad_route))

r = c1.call("session/prompt", {"sessionId": sid, "prompt": [{"type": "text", "text": "ACP_CALL_MCP use the tool"}]})
check("prompt end_turn", r.get("result", {}).get("stopReason") == "end_turn", str(r))
kinds = [u["sessionUpdate"] for u in c1.updates]
check("streamed tool_call + tool_call_update + message + usage",
      {"tool_call", "tool_call_update", "agent_message_chunk", "usage_update"} <= set(kinds), str(kinds))
done = [u for u in c1.updates if u["sessionUpdate"] == "tool_call_update" and u["status"] == "completed"]
check("MCP tool really executed (ECHO:hello-mcp)", any("ECHO:hello-mcp" in json.dumps(u.get("rawOutput")) for u in done), str(done))

c1.updates.clear()
rid = c1.send("session/prompt", {"sessionId": sid, "prompt": [{"type": "text", "text": "ACP_HOLD"}]})
c1.wait_update(lambda u: u["sessionUpdate"] == "agent_message_chunk")
c1._write({"method": "session/cancel", "params": {"sessionId": sid}})
r = c1.wait(rid)
check("cancel -> stopReason cancelled", r.get("result", {}).get("stopReason") == "cancelled", str(r))
again = c1.call("session/prompt", {
    "sessionId": sid, "prompt": [{"type": "text", "text": "after cancel"}]})
check("same ACP session prompts again after cancel",
      again.get("result", {}).get("stopReason") == "end_turn", str(again))
bad = c1.call("session/set_config_option", {"sessionId": sid, "configId": "provider", "value": "nope"})
check("unknown provider option rejected with actionable detail",
      "error" in bad and "no usable model routes" in bad["error"]["message"], str(bad))
c1.close()

# ---- disconnect during a turn, then resume through a fresh ACP client ------
c7 = AcpClient(*flags)
c7.call("initialize", {"protocolVersion": 1})
new = c7.call("session/new", {"cwd": str(repo)})
check("disconnect scenario session/new succeeds", "result" in new, str(new))
disconnect_sid = new.get("result", {}).get("sessionId")
rid = c7.send("session/prompt", {
    "sessionId": disconnect_sid, "prompt": [{"type": "text", "text": "ACP_HOLD disconnect"}]})
check("disconnect scenario turn started",
      c7.wait_update(lambda u: u["sessionUpdate"] == "agent_message_chunk"), str(c7.updates))
c7.close()
check("ACP adapter exits after client disconnect", c7.proc.poll() == 0, str(c7.proc.returncode))
c8 = AcpClient(*flags)
c8.call("initialize", {"protocolVersion": 1})
loaded = c8.call("session/load", {"sessionId": disconnect_sid, "cwd": str(repo)})
check("fresh ACP client loads disconnected thread", "result" in loaded, str(loaded))
continued = c8.call("session/prompt", {
    "sessionId": disconnect_sid, "prompt": [{"type": "text", "text": "after disconnect"}]})
check("fresh ACP client prompts after disconnect",
      continued.get("result", {}).get("stopReason") == "end_turn", str(continued))
c8.close()

# ---- native client on the same shared daemon ------------------------------
native = AppServerClient.connect(socket_path=sock, url=None, client_version="native-test")
native_events = queue.Queue()
native.on_notification = native_events.put
listed = native.request("thread/list", {})
check("native client sees ACP thread (resumable)", any(t["id"] == sid for t in listed["data"]))
loaded = native.request("thread/loaded/list", {})
check("thread still loaded in the shared server", sid in loaded["data"])
native.request("thread/resume", {"threadId": sid})
native.request("turn/start", {"threadId": sid, "input": [{"type": "text", "text": "ACP_HOLD native", "text_elements": []}]})
time.sleep(1.5)
c2 = AcpClient(*flags)
c2.call("initialize", {"protocolVersion": 1})
ld = c2.call("session/load", {"sessionId": sid, "cwd": str(repo), "mcpServers": mcp})
check("session/load of a GUI-loaded thread with same MCP verified", "result" in ld, str(ld))
check("history replayed as session/update",
      {"user_message_chunk", "agent_message_chunk"} <= {u["sessionUpdate"] for u in c2.updates}, str([u["sessionUpdate"] for u in c2.updates]))
busy = c2.call("session/prompt", {"sessionId": sid, "prompt": [{"type": "text", "text": "intrude"}]})
check("ACP prompt rejected during native turn", "error" in busy and "active turn" in busy["error"]["message"], str(busy))
active = native.request("thread/read", {"threadId": sid, "includeTurns": True})["thread"]
native_turn = next(t for t in active["turns"] if t["status"] == "inProgress")
native.request("turn/interrupt", {"threadId": sid, "turnId": native_turn["id"]})
time.sleep(1.0)
check("native turn unharmed by ACP rejection (interrupted cleanly, not corrupted)",
      native.request("thread/read", {"threadId": sid, "includeTurns": True})["thread"]["turns"][-1]["status"] == "interrupted")
miss = c2.call("session/load", {"sessionId": sid, "cwd": str(repo),
                                "mcpServers": [{**mcp[0], "name": "other"}]})
check("loading with extra session MCP attaches it to the live thread", "result" in miss, str(miss)[:200])

# ---- continue in a fresh ACP process on same id ---------------------------
c2.updates.clear()
r = c2.call("session/prompt", {"sessionId": sid, "prompt": [{"type": "text", "text": "continue please"}]})
check("fresh ACP process continues same thread", r.get("result", {}).get("stopReason") == "end_turn", str(r))
c2.close()
thread = native.request("thread/read", {"threadId": sid, "includeTurns": True})["thread"]
texts = json.dumps(thread["turns"])
check("same native thread holds ACP + native + continued turns",
      "ECHO:hello-mcp" in texts and "continue please" in texts and "ACP_HOLD native" in texts)

# ---- fail closed on route mismatch ----------------------------------------
c3 = AcpClient("--model", "other-model", "--model-provider", "no-such-provider")
c3.call("initialize", {"protocolVersion": 1})
mm = c3.call("session/load", {"sessionId": sid, "cwd": str(repo), "mcpServers": []})
check("unavailable provider fails closed on load", "error" in mm, str(mm))
c3.close()
models = [json.loads(line)["model"] for line in model_log.read_text().splitlines()]
check("every model request used the pinned model", set(models) == {"fake-model"}, str(set(models)))

c4 = AcpClient(*flags[:4])
c4.call("initialize", {"protocolVersion": 1})
sandbox_probe = c4.call("session/load", {"sessionId": sid, "cwd": str(repo), "mcpServers": []})
check("session without MCP request loads", "result" in sandbox_probe, str(sandbox_probe))
c4.close()

# ---- gap closures: live-thread MCP, exclusivity, cancel race, -c, cleanup ----
global_mcp = [e["name"] for e in native.request("mcpServerStatus/list", {"detail": "toolsAndAuthOnly"})["data"]]
check("session MCP never reached global config", "mcptest" not in global_mcp, str(global_mcp))

nt = native.request("thread/start", {"cwd": str(repo), "sandbox": "workspace-write", "approvalPolicy": "never"})["thread"]["id"]
native.request("turn/start", {"threadId": nt, "input": [{"type": "text", "text": "native hello", "text_elements": []}]})
time.sleep(2)
c5 = AcpClient(*flags)
c5.call("initialize", {"protocolVersion": 1})
attach = c5.call("session/load", {"sessionId": nt, "cwd": str(repo), "mcpServers": mcp})
check("ACP attaches session MCP to a live native thread", "result" in attach, str(attach))
r = c5.call("session/prompt", {"sessionId": nt, "prompt": [{"type": "text", "text": "ACP_CALL_MCP on native thread"}]})
check("MCP tool runs on the native thread", r.get("result", {}).get("stopReason") == "end_turn"
      and any("ECHO:hello-mcp" in json.dumps(u.get("rawOutput")) for u in c5.updates if u["sessionUpdate"] == "tool_call_update"), str(r))
conflict = c5.call("session/load", {"sessionId": nt, "cwd": str(repo),
                                    "mcpServers": [{**mcp[0], "args": [str(HERE / "mcp_echo_server.py"), "--different"]}]})
check("same MCP name with a different definition fails closed", "error" in conflict, str(conflict))
global_after = [e["name"] for e in native.request("mcpServerStatus/list", {"detail": "toolsAndAuthOnly"})["data"]]
check("native/global MCP view still excludes session MCP", "mcptest" not in global_after, str(global_after))

c5.updates.clear()
rid = c5.send("session/prompt", {"sessionId": nt, "prompt": [{"type": "text", "text": "ACP_HOLD exclusive"}]})
c5.wait_update(lambda u: u["sessionUpdate"] == "agent_message_chunk")
def rejected(method, params):
    try:
        native.request(method, params)
        return False
    except Exception as error:
        return "reserved" in str(error)
check("native turn/start rejected while ACP turn holds the thread",
      rejected("turn/start", {"threadId": nt, "input": [{"type": "text", "text": "x", "text_elements": []}]}))
active_turn = native.request("thread/read", {"threadId": nt, "includeTurns": True})["thread"]["turns"][-1]["id"]
check("native turn/steer rejected while ACP turn holds the thread",
      rejected("turn/steer", {"threadId": nt, "expectedTurnId": active_turn,
                              "input": [{"type": "text", "text": "x", "text_elements": []}]}))
c5._write({"method": "session/cancel", "params": {"sessionId": nt}})
check("exclusive ACP turn cancels", c5.wait(rid).get("result", {}).get("stopReason") == "cancelled")
time.sleep(0.5)
try:
    native.request("turn/start", {"threadId": nt, "input": [{"type": "text", "text": "after", "text_elements": []}]})
    freed = True
except Exception as error:
    freed = False
check("reservation released after the ACP turn", freed)
time.sleep(2)

c5.updates.clear()
rid = c5.send("session/prompt", {"sessionId": nt, "prompt": [{"type": "text", "text": "ACP_HOLD race"}]})
c5._write({"method": "session/cancel", "params": {"sessionId": nt}})
check("cancel sent right behind a prompt is honored", c5.wait(rid).get("result", {}).get("stopReason") == "cancelled")
c5.close()

c6 = AcpClient(*flags, "-c", "model_verbosity=\"low\"")
c6.call("initialize", {"protocolVersion": 1})
cfg = c6.call("session/load", {"sessionId": nt, "cwd": str(repo), "mcpServers": []})
check("-c override on an already-loaded thread fails closed", "error" in cfg and "-c" in cfg["error"]["message"], str(cfg))
c6.close()

def role_seen(text):
    entries = [json.loads(line) for line in model_log.read_text().splitlines()]
    entry = next(e for e in reversed(entries) if e["text"].startswith(text) and e["developer"])
    return entry["developer"][-1] if entry["developer"] else None

# ---- native title metadata without a turn ---------------------------------
name_client = AcpClient(*flags)
name_client.call("initialize", {"protocolVersion": 1})
created = name_client.call("session/new", {
    "cwd": str(repo), "_meta": {"xkodr/sessionName": "@team-lead-1288",
                               "xkodr/roleInstructions": "ROLE_NAME_NEW"}})
name_sid = created.get("result", {}).get("sessionId")
check("named session keeps its native thread id", name_sid and
      created["result"]["_meta"]["xkodr/nativeThread"]["threadId"] == name_sid, str(created))
name_thread = native.request("thread/read", {"threadId": name_sid, "includeTurns": True})["thread"]
check("new name is persisted without a turn", name_thread["name"] == "@team-lead-1288"
      and not name_thread["turns"], str(name_thread))
name_prompt = name_client.call("session/prompt", {
    "sessionId": name_sid, "prompt": [{"type": "text", "text": "ROLE_NAME_PROBE"}]})
name_list = native.request("thread/list", {})["data"]
check("named session appears in native list after a normal prompt",
      name_prompt.get("result", {}).get("stopReason") == "end_turn" and
      any(t["id"] == name_sid and t["name"] == "@team-lead-1288" for t in name_list))
check("name and role metadata coexist", role_seen("ROLE_NAME_PROBE") == "ROLE_NAME_NEW")
name_client.close()
name_client = AcpClient(*flags)
name_client.call("initialize", {"protocolVersion": 1})
loaded_name = name_client.call("session/load", {
    "sessionId": name_sid, "cwd": str(repo),
    "_meta": {"xkodr/sessionName": "@team-lead-renamed", "xkodr/roleInstructions": "ROLE_NAME_LOAD"}})
name_thread = native.request("thread/read", {"threadId": name_sid, "includeTurns": True})["thread"]
check("load renames the already-loaded native thread without a turn",
      loaded_name.get("result", {}).get("_meta", {}).get("xkodr/nativeThread", {}).get("threadId") == name_sid
      and name_thread["id"] == name_sid and name_thread["name"] == "@team-lead-renamed"
      and len(name_thread["turns"]) == 1 and any(
          t["id"] == name_sid and t["name"] == "@team-lead-renamed"
          for t in native.request("thread/list", {})["data"]), str(loaded_name))
name_client.call("session/prompt", {
    "sessionId": name_sid, "prompt": [{"type": "text", "text": "ROLE_NAME_LOAD_PROBE"}]})
check("load name and role metadata coexist", role_seen("ROLE_NAME_LOAD_PROBE") == "ROLE_NAME_LOAD")
untouched = name_client.call("session/load", {"sessionId": name_sid, "cwd": str(repo)})
check("load without metadata preserves the title", "result" in untouched and
      native.request("thread/read", {"threadId": name_sid})["thread"]["name"] == "@team-lead-renamed")
for invalid in (5, "  "):
    bad_name = name_client.call("session/load", {
        "sessionId": name_sid, "cwd": str(repo), "_meta": {"xkodr/sessionName": invalid}})
    check("invalid name is rejected without changing the title", bad_name.get("error", {}).get("code") == -32602 and
          native.request("thread/read", {"threadId": name_sid})["thread"]["name"] == "@team-lead-renamed", str(bad_name))
name_client.close()

c8 = AcpClient(*flags, "--role-instructions", "ROLE_FROM_FLAG")
c8.call("initialize", {"protocolVersion": 1})
r8 = c8.call("session/new", {"cwd": str(repo), "mcpServers": []})["result"]["sessionId"]
c8.call("session/prompt", {"sessionId": r8, "prompt": [{"type": "text", "text": "ROLE_PROBE_FLAG"}]})
check("--role-instructions reaches the sampling request", role_seen("ROLE_PROBE_FLAG") == "ROLE_FROM_FLAG")
r9 = c8.call("session/new", {"cwd": str(repo), "mcpServers": [], "_meta": {"xkodr/roleInstructions": "ROLE_FROM_META"}})["result"]["sessionId"]
c8.call("session/prompt", {"sessionId": r9, "prompt": [{"type": "text", "text": "ROLE_PROBE_META"}]})
check("_meta xkodr/roleInstructions overrides the flag", role_seen("ROLE_PROBE_META") == "ROLE_FROM_META")
bad = c8.call("session/new", {"cwd": str(repo), "mcpServers": [], "_meta": {"xkodr/roleInstructions": 5}})
check("non-string role is rejected", "error" in bad, str(bad))
c8.close()
c9 = AcpClient(*flags)
c9.call("initialize", {"protocolVersion": 1})
c9.call("session/load", {"sessionId": r9, "cwd": str(repo), "mcpServers": [], "_meta": {"xkodr/roleInstructions": "ROLE_RELOAD"}})
c9.call("session/prompt", {"sessionId": r9, "prompt": [{"type": "text", "text": "ROLE_PROBE_LOAD"}]})
check("session/load re-applies role instructions", role_seen("ROLE_PROBE_LOAD") == "ROLE_RELOAD")
c9.close()

native.close()
for p in procs:
    p.kill()
failed = [n for n, ok in results if not ok]
print(f"\n{len(results) - len(failed)}/{len(results)} passed; thread id {sid}")
sys.exit(1 if failed else 0)
