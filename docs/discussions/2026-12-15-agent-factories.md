# Xkodr agent factories

- **Review status:** proposal; no factory implementation authorized.
- **Evidence snapshot:** local `main` at `385cac9bb6`, `xkodr 2.5.1`,
  checked 2026-12-15. This checkout is seven commits ahead of `origin/main`.
- **Origin:** Bandloom multi-agent pilot.

> **Review ask:** decide whether the first slice and architecture direction
> below are the right plan. This document is not implementation approval.

## Decision brief

| Decision | Recommendation | Why / trade-off |
|---|---|---|
| **1. First slice** | One host-local factory; convert the current thread to Lead; internal task store; usable host-local web UI and factory-scoped task tools. | Provides a usable board while proving conversation preservation, persistence, and isolation before team orchestration. The TUI links to the web UI; the GUI renders it. |
| **2. Service boundary** | Keep the factory service and its SQLite store in the remote-agent broker; expose factory tools through the existing remote-agent extension path. | Reuses the thread-scoped extension and broker binding without putting factory identity in tool arguments or introducing a separate MCP server. Live tool visibility and factory authorization still need implementation. |
| **3. Existing messaging and goals** | Reproduce pilot failures, then extend existing message and goal-resume paths only where evidence shows a gap. | Message queueing, dedupe, goal status, and goal resume already exist, but have bounded guarantees and are not atomic with a future factory event store. |
| **4. Dynamic roles** | Keep role editing out of the first slice. Solve durable replacement across resume and compaction before choosing the delivery mechanism. | The `additionalContext` spike falsified the required replacement/persistence behavior. |

### First-slice implementation gap

`/factory new` converts the current session, so implement exposure of factory
tools to that running thread after it becomes Lead. Ordinary sessions must not
see or call them. Enforce authorization server-side using the persisted
factory/member binding. The existing remote-agent extension is the preferred
integration path; its current thread binding does not by itself provide
factory-specific visibility or authorization.

## System picture

The diagram distinguishes the proposed first slice from later team and
wake-up work:

```mermaid
flowchart LR
    U[User] -->|/factory new or factory_create| L[Existing Xkodr thread becomes Lead]
    L -->|factory-scoped task tools| M[Remote-agent extension]
    M -->|thread identity and persisted factory binding| S[Broker factory service]
    S --> D[(Host-local SQLite store)]
    S --> B[Host-local factory web UI]
    T[TUI] -->|opens link| B
    G[GUI] -->|renders view| B
    C[Browser on host] --> B

    S -. later .-> Q[Durable task-event queue]
    Q -. later .-> TL[Team lead and member sessions]
    TL -. later .-> M
```

In the first slice, the factory service owns the factory registry and task
state. The broker derives factory/member/role identity from a persisted
session binding; agents cannot select another factory by supplying an ID.
Team members and the task-event queue are later stages, not first-slice scope.

## Spike results

**Yes, both spikes ran** against the current app-server in the previous turn.
They used the RBE-built `xkodr 2.5.1` artifact (BuildBuddy invocation
`b61705d3-3e5a-4d6c-8f46-63271d46fe7e`), an isolated temporary home/workspace,
a local stdio MCP test server, and a local mock Responses API. No provider or
user service was contacted. On this follow-up, the source was unchanged, so I
did not rerun the harnesses; a cached RBE `--version` check confirmed the CLI
target remains up to date at `xkodr 2.5.1` (invocation
`5fd416a9-6ee7-4ff0-b9f6-c4e9afa77133`).

### Spike 1 — per-thread `config` can attach an MCP server

```mermaid
sequenceDiagram
    participant C as Test client
    participant A as Xkodr app-server
    participant T as New thread
    participant M as Temporary stdio MCP server
    C->>A: thread/start with config.mcp_servers.factory_spike
    A->>T: Start with per-thread config
    T->>M: MCP initialize and tools/list
    M-->>T: ping tool
    C->>A: mcpServerStatus/list for this thread
    A-->>C: factory_spike present
    C->>A: mcpServerStatus/list without thread ID
    A-->>C: empty server list
```

**Observed:** `factory_spike` started and exposed its `ping` tool for the
target thread; the global status list remained empty. **Conclusion:** scoped
attachment at thread creation works. This does not prove live-thread
attachment; the proposal now prefers the existing remote-agent extension
rather than a separate MCP server.

### Spike 2 — keyed `additionalContext` is not a durable replacement

The test sent `turn/start.additionalContext["factory-role"]` values and
captured the actual local mock Responses API inputs:

| Scenario | Model-input observation |
|---|---|
| First turn sends `role-v1` | `role-v1` appears. |
| Next turn changes key to `role-v2` | Both `role-v1` and `role-v2` appear; the earlier transcript item is not replaced. |
| Another turn repeats `role-v2` in the same process | No additional copy appears. |
| Restart, `thread/resume`, then turn without context | Both earlier entries remain in ordinary rollout history. |
| After resume, resend `role-v2` | A duplicate `role-v2` appears; the in-memory dedupe store was not restored. |
| Manually compact, restart/resume, then turn without context | The explicit keyed developer entries are absent from the next captured request; the compaction turn completed. |

```mermaid
flowchart LR
    A[Turn 1: role-v1] --> B[Turn 2: role-v2]
    B --> C[History contains v1 + v2]
    C --> D{Session restarted?}
    D -->|No: repeat v2| E[No duplicate in same live process]
    D -->|Yes: resume| F[Old history remains; in-memory key store is empty]
    F --> G[Resend v2 adds a duplicate]
    F --> H[Compact history]
    H --> I[Explicit developer role entries are dropped]
```

**Conclusion:** the API accepts keyed context, but does not implement
replacement or durable current-role semantics. `AdditionalContextStore` is
in-memory; compaction drops developer messages. The mock compaction summary
is not a durable keyed role entry. The broker-originated injection path was
not tested and is not exposed by the current remote session API.

## What current `main` already provides

| Area | Verified current behavior | Consequence for this proposal |
|---|---|---|
| Thread config | `ThreadStartParams` accepts `config`, `developer_instructions`, and `base_instructions` (`xkodr-rs/app-server-protocol/src/protocol/v2/thread.rs`). The spike proves per-thread MCP setup at start. | This is an available mechanism, not the preferred factory-tool path. |
| Remote session start | `remote_session_start` exposes workspace/path/model/effort; `_start` forwards cwd/model/effort (`remote-agent/remote-tools.json`, `remote-agent/xkodr_remote_agent/peer_sessions.py`). | Factory binding is absent; add it for factory members. |
| Remote-agent extension | The app-server adds remote tools during thread setup and dispatches calls to a thread-scoped extension (`xkodr-rs/app-server/src/remote_agent_extension.rs`). The extension checks the thread ID and binds to the broker (`remote-agent/xkodr_remote_agent/extension.py`). | Reuse this path, adding live factory-tool visibility and server-side factory authorization. |
| Additional context | Experimental keyed API (`xkodr-rs/app-server-protocol/src/protocol/v2/turn.rs`); in-memory store filters unchanged values (`xkodr-rs/core/src/state/additional_context.rs`); compaction drops developer messages (`xkodr-rs/core/src/compact_remote.rs`). | The spike found resume/compaction gaps; do not treat it as dynamic role storage. |
| Messages | Broker has `remote_session_message`, `remote_session_send`, and `remote_session_steer`. SQLite queue deduplicates message IDs and records delivery, with a one-hour expiry, bounded inbox, and host/thread/workspace/grant checks (`remote-agent/xkodr_remote_agent/messages.py`). | Not a blank-slate messaging feature. Pilot failures still need reproduction in their paired-host state. |
| Busy sessions | Send and steer are distinct; steer needs the active turn ID (`remote-agent/xkodr_remote_agent/peer_sessions.py`). | Preserve no-competing-turn behavior and test both idle and busy delivery paths. |
| Native goals | Goal status and resume tools already expose goal identity/revision and resolution (`remote-agent/xkodr_remote_agent/peer_sessions.py`). App-server receipt cache is process-local, limited to 24 hours/1,024 entries; scheduling failure returns `NotScheduled` and an error (`xkodr-rs/app-server/src/message_processor.rs`). | Verify restart idempotency and partial results before adding another goal API. |
| Goal budget | Native resume updates status and revision, not token budget (`xkodr-rs/state/src/runtime/goals.rs`). | A `null` uncapped budget is preserved by that update; atomicity with a separate factory queue is not provided. |
| Plugin context / roles | `README.fork.md` says plugin context is thread-scoped, inherited by subagents, read once at plugin load, and persistent once injected. Agent-role config applies at spawn time (`xkodr-rs/core-agent-role/src/role.rs`). | Neither is a factory-owned dynamic role store. |
| UI / runtime | No factory implementation, `/factory`, `factory_create`, or registry was found. Plugin panels are optional (`remote-agent/PLUGIN_PANELS.md`); Unix remote-agent packages bundle Python shared with the model router, while Windows has a separate router runtime (`scripts/xkodr_package/README.md`). | Factory UI and service lifecycle are new; a separate MCP server is not proposed. |

## User experience and authority model

### Intended user flow

1. From an ordinary session, `/factory new` or `factory_create` converts the
   **current thread** to Lead without losing the conversation.
2. The Lead creates tasks, asks the user only when blocked, and starts a team
   lead/member sessions in later stages.
3. `/factory` links to the host-local factory web UI; the GUI renders that
   view. A later switcher opens the selected factory and its Lead.
4. One factory board can cover one or more repositories; repository and topic
   are task fields/filters, not board partitions.

### Role data

| Layer | Owner | Change behavior |
|---|---|---|
| Built-in defaults | Xkodr release | Seed installation defaults; upgrades show a diff and never overwrite user edits. |
| Installation defaults | User | Apply to newly created factories only. |
| Factory roles | Factory | Copy installation defaults; changes apply to that factory from the next turn. |

- Each factory role records source-default version and local edits; users can
  compare, reset, or explicitly adopt a newer default.
- Users can create named roles that Xkodr does not ship, at installation or
  factory scope. Factory-only roles have no source default to compare or
  reset against; installation roles are copied into new factories like other
  installation defaults. Custom roles use the same versioning, explicit
  scope, approval, and permission enforcement as shipped roles.
- Role updates require explicit `factory` or `installation` scope. An
  installation update is only a proposal until user approval through the
  Lead's `request_user_input`; user can optionally apply it to the current
  factory.
- Task updates record the actor's role version.
- Role text describes responsibilities, not authority. Spend, credentials,
  Git push, hardware/capture, user notification, and role changes are enforced
  by tool permissions and session policy.
- Defaults for `lead`, `team-lead`, `developer`, `tester`, and `reviewer`
  encode one owner per task, bounded assignments, independent review/testing,
  exception-only reporting, evidence-backed decisions, and Lead-only user
  contact. Derive their initial instructions from the Bandloom Lead's pilot
  experience when available; the paired `leda` host was unreachable during
  the initial request.

### Tracker and communication

- Internal SQLite store is the default tracker. Optional Jira is that
  factory's sole source of truth; no two-way sync in v1. Refuse Jira mode when
  its MCP server is unavailable instead of silently falling back.
- Only the Lead contacts the user, using `request_user_input` linked to the
  blocking task.
- Proposed initial factory tools: `task_create`, `task_claim`, `task_update`,
  `task_block`, `task_close`, `decision_record`, `role_get`, `role_update`,
  and `team_member_start`. Identity comes from the session binding, never
  arguments.

## Proposed implementation order

**This is an order for approval, not authorization to start coding.**

```mermaid
flowchart TD
    S0[Spikes complete] --> S1[1. One factory, Lead, local tasks, host-local web UI]
    S1 --> S2[2. Member lifecycle and persisted binding]
    S2 --> S3[3. Durable events using existing message and goal APIs]
    S3 --> S4[4. Versioned roles with resume and compaction semantics]
    S4 --> S5[5. Team operations, decisions, dependencies, user blockers]
    S5 --> S6[6. Switcher, richer board, filters, optional Jira]
```

### First slice — smallest useful vertical path

**Include**

- Host-local factory registry and internal SQLite task store.
- One `factory_create` / `/factory new` path that binds the existing thread as
  Lead without changing its conversation.
- A usable host-local web UI showing the board, task details, and Lead/session
  context. The TUI links to it, the GUI renders it, and a browser on the host
  can open it directly.
- Bound-Lead `task_create`, `task_update`, and `task_list`.
- Server-derived identity and a hard check that ordinary threads cannot list
  or invoke factory tools.
- Live exposure of factory tools after the existing thread becomes Lead, using
  the remote-agent extension path with server-side authorization.
- Persistence across broker restart.
- Bind the web UI to localhost. Remote access and the authentication and
  authorization needed to expose it beyond the host are future work. This
  does not replace server-side factory tool permissions.

**Defer**

Team members, dynamic roles, task wake-ups, external trackers, remote web
access, multi-repository filters, and cost/retro reporting.

**Acceptance for this slice**

1. Create from a running session; verify thread ID and prior conversation
   remain.
2. Create, update, and list a task through the bound Lead.
3. Restart the broker; verify the factory and task remain.
4. Verify an ordinary session cannot see or call factory tools.
5. Open the host-local web UI directly in a browser, follow the TUI link, and
   open it in the GUI; verify each shows the factory board, task details, and
   Lead/session context.

Live tool exposure and factory authorization are implementation work in this
slice, not a prerequisite spike. Acceptance must exercise both after bootstrap.

### Later stages

2. Add explicit member records and factory binding to
   `remote_session_start`; restore binding on resume and prevent accidental
   inheritance. Test two factories plus one ordinary session.
3. Reproduce the reported paired-host authorization/steer failures. Connect
   task events to existing send/steer/goal-resume APIs with durable
   acknowledgment, restart/retry handling, and partial-result reporting.
   Idle and busy targets must not receive competing turns.
4. Add installation/factory role copies and user-created roles, explicit
   scope, approval, version audit, and durable replacement semantics. Re-test
   compaction and resume before selecting `additionalContext` as the
   transport.
5. Add team lead/member start, dependencies/blockers, evidence-backed
   decisions, Lead-mediated user questions, and roster updates.
6. Add multi-factory switching, richer board/decision/cost views,
   repository/topic filters, and optional Jira mode.

## Pilot reports to verify

| Pilot observation | Current-main status |
|---|---|
| `remote.session_message` sometimes returned `unauthorized`. | Not reproduced in this review; current broker authorizes by host/thread/workspace/grant. Recreate the paired-host grant and workspace state before diagnosing. |
| `remote.session_steer` returned `invalidRequest` or internal error for a busy session. | Not reproduced in this review; current steer requires the exact active turn ID. Capture the target's active turn and broker error for a faithful scenario. |
| Coordinator could not resume a blocked native goal. | Goal status/resume tools already exist. Test the pilot's exact identity, revision, request ID, process-restart, budget, and scheduling state before changing them. |
| Decisions were forgotten; agents re-asked questions; status messages were noisy. | Product motivation from the pilot, not a current-main behavior demonstrated by these spikes. Factory task/decision state and exception-only communication are proposed remedies. |
| Role guidance in an `AGENTS.md` pointer was missed. | Pilot report. Factory-owned roles are proposed; current plugin context/agent-role config does not provide their dynamic semantics. |

## Complete proposal acceptance

- Two factories have independent boards/rosters; switching opens the selected
  factory. One board can span repositories and filter by repository.
- Non-factory sessions cannot discover/call factory tools; members cannot
  access another factory or impersonate roles via arguments.
- Factory role updates affect only that factory at the next turn; task events
  record role version. Installation changes require one user approval and
  affect new factories only unless explicitly applied to the current one.
- A user-blocked task can resume its owner's same goal while idle or busy;
  replaying an event produces no duplicate turn.
- The view reflects task transitions without agent-generated status messages.
- Jira mode uses Jira as the single source of truth when available and refuses
  to start when its MCP server is unavailable.

## Non-goals for v1

Two-way tracker sync, cross-host factories, automatic role inference,
autonomous spending, and replacing existing `spawn_agent` subagents.
