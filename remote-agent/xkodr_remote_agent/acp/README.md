# xkodr-acp

An [Agent Client Protocol](https://agentclientprotocol.com) (v1) agent for Xkodr. It is a
client of the **shared host app-server** (the same one the TUI and GUI use); it does not
embed a server and contains no ACP code in the Rust core.

    xkodr-acp [--socket PATH | --url ws://HOST:PORT] [--model M --model-provider P]
              [--ask-for-approval untrusted|on-request|never] [--sandbox MODE]
              [--dangerously-bypass-approvals-and-sandbox] [-c key=value]...

The default socket is `$XKODR_HOME/app-server-control/app-server-control.sock`. It fails
with a clear error when no app-server is listening.

- `session/new` → `thread/start`; `sessionId` is the native thread id (`xkodr resume <id>`).
- `session/load` → `thread/resume`, replaying stored items as `session/update`.
- `session/prompt` → `turn/start` with `requireModelProvider`; streams messages, thoughts,
  plans, tool calls and `usage_update`; `session/cancel` → `turn/interrupt`.
- Approvals (command, file change, MCP tool) → `session/request_permission`.
- `configOptions` `model` and `provider`; `session/set_config_option` re-pins the thread.
- `_meta["xkodr/sessionIdentity"]` (initialize), `_meta["xkodr/nativeThread"]` and
  `_meta["xkodr/authority"]` (new/load) report the identity, route and effective
  approval/sandbox. They are self-reported. ACP approval prompts are not an OS sandbox.

Every prompt re-resumes the thread, then fails closed if the server's model, provider,
approval policy, sandbox, or live MCP server names differ from what the session requires,
or if another client has an active turn on the thread.

Acceptance: `functional/acp/acceptance.py XKODR_BINARY PAYLOAD.pyz WORKDIR` starts an
isolated app-server and a localhost fake model.
