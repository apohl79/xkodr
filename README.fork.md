# Xkodr Fork Notes

`main` is the canonical `apohl79/codex` branch. Xkodr is a fork of OpenAI
Codex that carries its own features, release tooling, and fixes.

The primary CLI command is `xkodr`; `xedoc` remains available as a
compatibility command. Home-directory selection uses `XKODR_HOME`, then legacy
`XEDOC_HOME`; without either, an existing `~/.xedoc` directory is renamed to
`~/.xkodr`, which is also the default for new installs. Other `XKODR_*`
environment variables and `~/.xedoc` paths remain compatibility identifiers.

This file is the single source of truth for the fork feature/fix inventory.

The inventory below lists behavior that is present on the fork and not in the
upstream release baseline being compared during a fork upgrade.

## Fork-Only Inventory

### TUI `@` File-Path Completion

The fork extends the composer `@` picker beyond the upstream project-file fuzzy
search path.

- Bare `@query` tokens still use project fuzzy search.
- Path-like tokens use direct filesystem completion, including absolute paths,
  relative paths, `./`, `../`, and `~/`.
- Directory results can be accepted with Tab to descend into that directory
  while keeping the completion popup open.
- File and directory matches are sorted with directories first.
- Stale asynchronous search results are ignored when the input query has moved
  on.
- The popup supports page up/down and keeps the active match visible when the
  result set is larger than the rendered window.
- The selected row keeps the `> ` gutter marker and uses a dark gray background:
  `Color::Rgb(55, 60, 67)`.
- Snapshot coverage verifies selected-row rendering.

Primary files:

- `xkodr-rs/tui/src/file_search.rs`
- `xkodr-rs/tui/src/file_search_tests.rs`
- `xkodr-rs/tui/src/bottom_pane/chat_composer.rs`
- `xkodr-rs/tui/src/bottom_pane/file_search_popup.rs`
- `xkodr-rs/tui/src/bottom_pane/mentions_v2/popup.rs`
- `xkodr-rs/tui/src/bottom_pane/mentions_v2/render.rs`

### Custom TUI Status Line

The fork adds configurable status-line support for the TUI, including a custom
external command mode.

- `/statusline` setup can enable a built-in status line, select individual
  built-in items, toggle theme colors, or enable a custom command.
- Config keys include `status_line`, `status_line_use_colors`, and
  `status_line_command`.
- Custom commands can be configured as a shell command string or as an argv
  list.
- The setup flow defaults the command path to `~/.xkodr/statusline.sh`.
- The TUI runs custom status-line commands asynchronously and sends a
  Claude-compatible JSON payload on stdin.
- The payload retains `harness: "xkodr"` as a legacy compatibility key; other
  metadata includes session name, task indicator, context-window usage, token usage, git/project
  details, model/reasoning settings, approval and sandbox status, rate-limit
  information, and current status text.
- Custom status-line context usage aligns with `/status` output.
- The built-in status line is hidden while a custom command is pending so stale
  built-in content does not flash as a fallback.
- Custom command failures and status-line errors are surfaced instead of being
  silently replaced.
- Status-line output is preserved across TUI clear/rebuild flows when the
  configured command has not changed.
- The installed `scripts/statusline.sh` uses `·` as its status-segment
  separator.
- The installed script renders a non-default reasoning effort beside the model.
  Set `ENABLE_REASONING=0` to hide that segment.
- The installed script can render live token-optimizer savings (`saved 18.7k
  (~$0.12)`) when `ENABLE_TOKEN_SAVINGS=1`; it is disabled by default.

Primary files:

- `xkodr-rs/config/src/types.rs`
- `xkodr-rs/tui/src/bottom_pane/status_line_setup.rs`
- `xkodr-rs/tui/src/chatwidget/status_controls.rs`
- `xkodr-rs/tui/src/chatwidget/status.rs`
- `xkodr-rs/tui/src/chatwidget/status_surfaces.rs`
- `xkodr-rs/tui/src/status_line_command.rs`
- `scripts/statusline.sh`

### TUI Session Name Composer Label

The fork shows the current session name as an accent-colored title on the
composer border when a name is set.

- Named or renamed threads render the session name without brackets on the
  rounded composer border. The title has its own darker border background while
  the name text uses the session-name accent color.
- Empty or whitespace-only names are hidden.
- Long names are truncated with an ellipsis to preserve composer layout.
- Session-load and thread-name-update paths both keep the composer label in
  sync.
- Snapshot coverage verifies session-load rendering, rename rendering, and
  truncation.

Primary files:

- `xkodr-rs/tui/src/bottom_pane/chat_composer.rs`
- `xkodr-rs/tui/src/bottom_pane/mod.rs`
- `xkodr-rs/tui/src/chatwidget/session_flow.rs`
- `xkodr-rs/tui/src/chatwidget/tests/status_and_layout.rs`

### Terminal Title Identity Fallback

The fork keeps the terminal title meaningful before a thread has a stable name.

- When a configured terminal-title thread element has no usable thread name,
  it falls back to the project or working-directory name rather than displaying
  an opaque thread ID.

Primary files:

- `xkodr-rs/tui/src/chatwidget/status_surfaces.rs`
- `xkodr-rs/tui/src/terminal_title.rs`

### City Lights (Doom Emacs) Color Theme

The fork ships a bundled City Lights syntax highlighting theme and remaps all
TUI chrome colors to the City Lights palette.

- `[tui] theme = "city-lights"` selects the bundled syntax theme.
- The embedded `city-lights.tmTheme` ships in the binary and is listed in the
  `/theme` picker.
- A `CityLightsStylize` extension trait replaces ratatui ANSI color chaining:
  `.cl_cyan()` → `#008B94`, `.cl_green()` → `#5CD6B6`,
  `.cl_red()` → `#D95468`, `.cl_magenta()` → `#A06BEA`.
- The composer uses a full rounded-corner border with the session name rendered
  as an unbracketed title. The title background is darker than the border and
  the text uses the session-name accent color.
- The composer prompt uses `❯` in City Lights magenta (`.cl_magenta()`).
- Chat history user messages use `❯` as the prefix in City Lights magenta.
- Diff backgrounds, accents, and status-line theme styles all derive from the
  City Lights palette constants.

Primary files:

- `xkodr-rs/tui/src/city_lights.rs`
- `xkodr-rs/tui/src/style.rs`
- `xkodr-rs/tui/src/render/highlight.rs`
- `xkodr-rs/tui/src/render/themes/city-lights.tmTheme`
- `xkodr-rs/tui/src/bottom_pane/chat_composer.rs`
- `xkodr-rs/tui/src/history_cell/messages.rs`

### Automatic Session Naming

The fork can generate short session names automatically from the conversation
without changing the visible model response.

- Generated names are capped at 32 characters.
- The side-band naming task runs after completed turns and can refresh a
  generated name as the conversation changes.
- App-server sessions can request a generated name mid-turn from early
  streaming assistant text.
- Manual `/rename` names are treated as explicit user overrides and are not
  overwritten by generated names.
- Generated names persist through the same thread metadata path as manual
  names, so session-name rendering, status-line payloads, history, and resume
  views consume them uniformly.
- Thread title metadata records whether a name is derived, generated, or set by
  the user, and app-server `thread/name/updated` notifications expose that
  source.
- The `auto_session_name` setting defaults to enabled and can be toggled with
  `/rename --auto on|off`.
- The optional `model_fast` setting can select the cheaper side-band model for
  non-OpenAI providers. OpenAI providers prefer an available `mini` model.
- Unsafe display characters are stripped from generated names, and
  secret-shaped generated names fall back to a generic safe label.
- Generated names preserve whole words, trim repeated title prefixes, handle
  malformed model output, and accumulate both final message items and
  `response.output_text.delta` chunks.

Primary files:

- `xkodr-rs/core/src/session/session_name.rs`
- `xkodr-rs/app-server/src/auto_session_name.rs`
- `xkodr-rs/app-server/src/thread_state.rs`
- `xkodr-rs/app-server-protocol/src/protocol/v2/thread.rs`
- `xkodr-rs/state/migrations/0040_threads_title_source.sql`
- `xkodr-rs/state/src/model/thread_metadata.rs`
- `xkodr-rs/thread-store/src/local/update_thread_metadata.rs`
- `xkodr-rs/tui/src/chatwidget/slash_dispatch.rs`
- `xkodr-rs/tui/src/config_update.rs`

### Persistent Active Task List

The fork keeps the current `update_plan` checklist visible in the TUI while a
task is running.

- The active checklist is rendered directly above the user entry field.
- Completed, in-progress, and pending steps use distinct markers and styling.
- Empty plan steps are ignored.
- Long task lists are capped in the bottom pane with an overflow row.
- The list clears when a task starts fresh or completes.
- Replayed plan updates are ignored unless a task is currently running.
- Snapshot and layout tests cover the rendered list and task lifecycle.

Primary files:

- `xkodr-rs/tui/src/bottom_pane/active_task_list.rs`
- `xkodr-rs/tui/src/bottom_pane/mod.rs`
- `xkodr-rs/tui/src/chatwidget/turn_runtime.rs`
- `xkodr-rs/tui/src/chatwidget/tests/status_and_layout.rs`

### Active Agent and Thread Context UI

The fork keeps multi-agent and side-thread context visible without replacing the
custom status line.

- Active child agents are listed above the active task list in the bottom pane.
- Each active-agent row shows the canonical child `agent_path` name, elapsed
  runtime, provider/model metadata when available, and actual input/output
  token usage while the child is running. It never substitutes a provider
  nickname after thread navigation.
- Token counts are dimmed and use compact `↓input` and `↑output` labels.
- Live child usage and cost contribute to the parent session totals before the
  child completes, then transfer cleanly to final totals without double-counting.
- The active-agent list caps visible rows and summarizes overflow.
- Agent metadata comes from child-agent activity and thread session state. It
  does not fall back to the parent session provider/model.
- `Interacted with` transcript cells are hidden because they add no useful
  activity detail.
- Parent-owned tracking retains bounded recent child activity and, every
  12 seconds when new activity exists, asks the parent session's fast model for
  a short summary. OpenAI parents select an available mini model. The summary
  request has tracing diagnostics for timer ticks, request start, completion,
  empty result, and failure.
- A newly spawned child begins as `Working...`; later summaries replace that
  placeholder when a successful parent-owned request completes.
- The footer renders active thread context on the right side, including side
  thread names and active-agent labels.
- Active thread labels are dimmed right-side context, not status-line segments.
- Goal status and other right-side indicators remain visible alongside the
  active thread label when space allows.
- Active agent lifecycle state is updated on spawn, resume, interrupt, message,
  and completion paths.
- The `Agents` and `Tasks` labels alone use their light-gray header background;
  their leading bullets and task-progress counters retain the normal background.

Primary files:

- `xkodr-rs/protocol/src/protocol.rs`
- `xkodr-rs/app-server-protocol/src/protocol/event_mapping.rs`
- `xkodr-rs/tui/src/app/agent_navigation.rs`
- `xkodr-rs/tui/src/app/session_lifecycle.rs`
- `xkodr-rs/tui/src/app/thread_routing.rs`
- `xkodr-rs/tui/src/bottom_pane/active_agent_list.rs`
- `xkodr-rs/tui/src/bottom_pane/footer.rs`
- `xkodr-rs/tui/src/bottom_pane/mod.rs`
- `xkodr-rs/tui/src/multi_agents.rs`
- `xkodr-rs/core/src/agent/control.rs`
- `xkodr-rs/core/src/session/turn.rs`

### Multi-Agent Configuration and Safety

The fork adds provider and depth controls for multi-agent sessions.

- Provider definitions support `namespace_tools` so tool names can be scoped
  for providers that require namespaced tool identifiers.
- `agent_max_depth` is copied into V2 agent control and enforced by the V2
  `spawn_agent` handler, preventing children from exceeding the configured
  nesting limit.
- The `openai_developer_docs` feature flag is forwarded into MCP runtime setup,
  so the developer-docs MCP surface follows the configured feature gate.

Primary files:

- `xkodr-rs/config/src/thread_config.rs`
- `xkodr-rs/core/src/config/mod.rs`
- `xkodr-rs/core/src/session/config_lock.rs`
- `xkodr-rs/core/src/tools/handlers/multi_agents_v2/spawn.rs`
- `xkodr-rs/core/src/session/mcp_runtime.rs`

### Cost and Provider Pricing

The fork records session cost in USD from provider token usage and supports
provider-specific pricing overrides.

- Built-in OpenAI provider configuration can override `model_prices`.
- Pricing supports standard and over-272K-token long-context rates for input,
  cached input, and output tokens.
- Session cost is aggregated as turns and live subagents report usage; models
  without a configured price remain unpriced rather than guessed.

Primary files:

- `xkodr-rs/config/src/types.rs`
- `xkodr-rs/core/src/session/mod.rs`
- `xkodr-rs/core/src/token_usage.rs`
- `xkodr-rs/tui/src/token_usage.rs`

### State Database and Replay Compatibility

The fork preserves local state compatibility across the 0.144-to-0.145
upgrade and downgrade validation path.

- State initialization repairs the historical fork title-source migration only
  when its legacy row is present, leaving upstream migration history intact.
- This prevents a modified migration checksum from blocking the newer binary
  while preserving the older fork build's ability to open the database.
- App-server token-usage replay tolerates paginated thread metadata so resumed
  sessions retain the correct metadata and token-usage state.

Primary files:

- `xkodr-rs/state/src/migrations.rs`
- `xkodr-rs/state/src/migrations_tests.rs`
- `xkodr-rs/app-server/src/request_processors/token_usage_replay.rs`
- `xkodr-rs/app-server/src/request_processors/thread_processor.rs`

### Hook Output Visibility

The fork makes hook transcript output configurable while keeping the default TUI
quiet.

- `show_hook_output` defaults to `false`.
- Successful hooks with no visible output stay hidden after completion.
- Long-running hooks reveal only after a short delay to avoid viewport flashes.
- Quiet successful hooks linger briefly if they became visible.
- Failures, blocked/stopped hooks, and hooks with persistent output remain in
  history.
- Setting `show_hook_output = true` renders completed hook output entries.

Primary files:

- `xkodr-rs/config/src/config_toml.rs`
- `xkodr-rs/core/src/config/mod.rs`
- `xkodr-rs/core/config.schema.json`
- `xkodr-rs/tui/src/chatwidget/hook_lifecycle.rs`
- `xkodr-rs/tui/src/history_cell/hook_cell.rs`

### Multi-Provider Agent Message Delivery

The fork carries fixes for mixed-provider multi-agent sessions.

- Non-OpenAI parent providers send `spawn_agent`, `send_message`, and
  `followup_task` traffic as plaintext `agent_message` envelopes.
- OpenAI parent providers keep using encrypted content for agent-message tool
  traffic.
- Mixed OpenAI-to-Claude delivery avoids passing unreadable encrypted payloads
  to non-OpenAI child agents when plaintext is required.
- Agent-message serialization includes task name, sender, and payload headers
  for plaintext envelopes.
- Tests cover OpenAI encrypted delivery and non-OpenAI plaintext delivery.

Primary files:

- `xkodr-rs/core/src/agent/control.rs`
- `xkodr-rs/core/src/tools/handlers/multi_agents_v2.rs`
- `xkodr-rs/core/src/tools/handlers/multi_agents_v2/message_tool.rs`
- `xkodr-rs/core/src/tools/handlers/multi_agents_v2/spawn.rs`
- `xkodr-rs/core/tests/suite/subagent_notifications.rs`

### Inter-Agent Trace Diagnostics

The fork adds opt-in API tracing for debugging inter-agent request and stream
payload shape without writing full sensitive payloads by default.

- Setting `XKODR_INTER_AGENT_TRACE` to a file path enables JSONL trace output.
- Setting `XKODR_INTER_AGENT_TRACE_FULL=1` alongside the trace path records
  complete Responses sampling request bodies as `sampling_request` entries.
  This is opt-in because the bodies include the full prompt and context.
- The trace records request, websocket request, and stream-event summaries.
- Trace entries include request method/path, top-level body keys, input length,
  agent-message summaries, encrypted-content summaries, item identifiers, and
  compact string previews.
- Long string values are summarized rather than fully copied.
- The trace path is append-only for the current process.

Primary files:

- `xkodr-rs/xkodr-api/src/inter_agent_trace.rs`
- `xkodr-rs/xkodr-api/src/endpoint/responses_websocket.rs`
- `xkodr-rs/xkodr-api/src/endpoint/session.rs`
- `xkodr-rs/xkodr-api/src/sse/responses.rs`

### Provider Stream and Error Handling Fixes

The fork includes provider-compatibility fixes that should be preserved across
upstream rebases.

- Responses-provider streams preserve streamed assistant text even when a
  provider closes without a final completed response event.
- Claude prompt-too-long errors are mapped to the standard context-window
  exhaustion path so the TUI and core recovery behavior treat them consistently.

Primary files:

- `xkodr-rs/core/src/session/turn.rs`
- `xkodr-rs/core/tests/suite/stream_no_completed.rs`
- `xkodr-rs/xkodr-api/src/api_bridge.rs`
- `xkodr-rs/xkodr-api/src/api_bridge_tests.rs`

### Queued Input Recall Cleanup

The fork fixes TUI prompt-history recall when input has already been queued or
sent as a pending steer.

- Recalling a queued message removes the matching queued input instead of
  leaving it to be submitted later.
- Recalling a pending steer removes the matching pending steer.
- Stale pending-steer operations are detected and ignored after the matching
  input has been recalled.
- Recall matching handles text, image attachments, and paste placeholders.

Primary files:

- `xkodr-rs/tui/src/app_command.rs`
- `xkodr-rs/tui/src/chatwidget/input_queue.rs`
- `xkodr-rs/tui/src/chatwidget/input_restore.rs`
- `xkodr-rs/tui/src/chatwidget/input_submission.rs`
- `xkodr-rs/tui/src/chatwidget/user_messages.rs`

### Xkodr Release Packaging

The fork adds release helpers for building Xkodr packages from `main`.

- `scripts/build_xkodr_release.py` and `scripts/build_xkodr_release.sh` provide
  release entry points.
- `scripts/xkodr_release.py` contains the shared release implementation.
- `scripts/install/install.sh` installs the Xkodr binary release for the
  current `v*` tag.
- The default release ref is `main`.
- The default output directory is `dist/xkodr`.
- The release helper verifies that the current checkout matches the requested
  ref.
- The helper requires `xkodr-rs/Cargo.toml` and `xkodr-rs/Cargo.lock` to be
  clean before packaging by default. Pass `--allow-dirty --skip-github-release`
  to build a local package from uncommitted manifest changes; dirty builds
  cannot create or upload a GitHub release.
- macOS package signing requires a non-placeholder Developer ID Application
  identity.
- The signing identity defaults to the sole Developer ID Application
  certificate returned by the macOS keychain.
- macOS releases sign the CLI and bundled remote-agent Python and native
  extensions before the package hashes are written. Pass `--notarize` to submit
  the complete signed package ZIP with `xcrun notarytool`. Store credentials
  with `xcrun notarytool store-credentials`. If exactly one matching
  profile is in the macOS keychain, it is selected automatically; otherwise
  pass the profile with `--notarytool-keychain-profile` or
  `APPLE_NOTARYTOOL_KEYCHAIN_PROFILE`.
- The helper builds `xkodr-cli` with Bazel by default.
  Pass `--build-system cargo` to use the previous Cargo `--locked` path.
- Bazel builds use the `xkodr-release` configuration, which matches the Cargo
  release profile's optimization, ThinLTO, codegen-unit, and unstripped
  line-table settings. Split debug info is disabled so macOS linking works on
  Linux remote executors. A configured remote executor/cache is used
  automatically.
- `--bazel-build-jobs` limits only Bazel's local action scheduler, without
  changing remote action concurrency. `--bazel-max-heap-mb` caps the local
  Bazel server JVM heap. Omitting either flag preserves the Bazel configuration.
- Bazel outputs are downloaded and copied to a local staging directory before
  codesign mutates them. Signing, verification, packaging, and publishing remain
  local.
- Cargo fallback builds preserve incremental artifacts by using the current
  checkout and `xkodr-rs/target` as the default target directory. They limit
  default Cargo parallelism while respecting `--cargo-build-jobs`,
  `XKODR_CARGO_BUILD_JOBS`, and Cargo's native `CARGO_BUILD_JOBS`.
- The helper can auto-repair stale workspace package versions in
  `xkodr-rs/Cargo.lock` before a locked release build.
- The release version is `[workspace.package].version` in
  `xkodr-rs/Cargo.toml`; GitHub release tags are `v[version]`. Release notes
  list Xkodr commits grouped by Conventional Commit type and do not mention the
  upstream Codex version.
- The installer targets GitHub releases in `apohl79/codex`, resolves the
  current tag from a checked-out `v*` tag, `[workspace.package].version`, or
  the latest GitHub release, and verifies the uploaded asset SHA-256 before
  installing.
- Packages bundle `rg` from the ripgrep DotSlash manifest; the upstream
  `codex-zsh` artifact is not fetched or shipped.
- Unix packages install the `xkodr-session` control CLI beside `xkodr`; the
  `xedoc` compatibility command is also installed. On the
  first interactive install, the installer asks whether `~/.zshrc` should
  start the local app-server daemon; the enabled or disabled choice is saved
  under `XKODR_HOME/app-server-daemon/zshrc-start` and reused on updates.
- The release helper creates the matching GitHub release in `apohl79/codex` if
  it does not already exist.
- The release helper uploads generated archives to the release with clobbering
  enabled so rebuilding the same version replaces the previous asset.
- The release helper uses the stored `apohl79` `gh` token by default for release
  publishing, while respecting an explicit `GH_TOKEN` or `GITHUB_TOKEN`.

### macOS Binary Auto-Updates

The macOS standalone binary checks `apohl79/codex` for the latest release when
an interactive TUI session starts. When a newer release is available, Xkodr
offers the update prompt. Confirming the update runs
`scripts/install/install.sh`, which verifies the release archive SHA-256,
switches the standalone package symlink, and launches the new `xkodr` command
with the original arguments.

- Self-update is limited to macOS release builds; other targets are told to
  update manually from the GitHub releases page.
- The upstream npm, Homebrew, and `chatgpt.com/codex` installer update paths
  and the announcement-tip fetch are removed.

Primary files:

- `xkodr-rs/tui-transcript/src/update_action.rs`
- `xkodr-rs/tui-transcript/src/update_versions.rs`
- `xkodr-rs/tui/src/update_prompt.rs`
- `xkodr-rs/tui/src/updates.rs`
- `xkodr-rs/cli-runtime/src/lib.rs`
- `xkodr-rs/app-server-daemon/src/update_loop.rs`

Primary files:

- `scripts/xkodr_release.py`
- `scripts/build_xkodr_release.py`
- `scripts/build_xkodr_release.sh`
- `scripts/xkodr-session`
- `scripts/install/install.sh`
- `scripts/xkodr_package/cli.py`

### Repository Hygiene

The fork carries small repository-maintenance changes that support local
development and release hygiene.

- `.gitleaksignore` includes entries for upstream fixture secrets that can trip
  local scans.
- Generated files and TUI snapshots are refreshed after release rebases when
  upstream changes require it.
- Xkodr uses its own semantic version, starting at `1.0.0`, stored in
  `[workspace.package].version` in `xkodr-rs/Cargo.toml` (and mirrored in
  `xkodr-rs/Cargo.lock`). Every `main` commit that changes binary-shipped
  code bumps it per Conventional Commits: `feat` → minor, `fix`/`perf`/
  `refactor` → patch, `!`/`BREAKING CHANGE` → major. Documentation,
  installer-only, test-only, and instruction-only commits do not bump it.

Primary files:

- `.gitleaksignore`
- `xkodr-rs/Cargo.toml`
- `xkodr-rs/tui/src/**/*.snap`

### Plugin Context

Plugins can declare static, position-aware instruction blocks in `plugin.json`
that Xkodr injects into every model API call via the `ContextContributor`
pipeline. This replaces hook-based periodic reminders with zero per-turn
overhead.

```json
{
  "context": {
    "thread": [
      {
        "slot": "contextual_user",
        "position": "preamble",
        "text": "Repository-wide rules: never commit secrets."
      },
      {
        "slot": "contextual_user",
        "position": "supplement",
        "text": "[post-turn] Check whether project context needs updating.",
        "condition_shell": "test \"${PROJECT_CONTEXT_ENABLED:-0}\" = 1"
      }
    ]
  }
}
```

**Slots** route to API message roles:

| Slot | API role | Behavior |
|------|----------|----------|
| `developer_policy` | Developer (system) | Aggregated with other developer instructions |
| `developer_capabilities` | Developer (system) | Same bucket as `developer_policy` |
| `contextual_user` | User message | Same slot as AGENTS.md; diffed and persisted |
| `separate_developer` | Separate developer message | Isolated from other developer sections |

**Position** only applies to `contextual_user` slot entries. For
`developer_policy`, `developer_capabilities`, and `separate_developer`, the
position field is ignored — those slots map to system/developer messages where
there is no AGENTS.md ordering concept.

| Position | Slot | Effect |
|----------|------|--------|
| `preamble` | `contextual_user` only | Before AGENTS.md |
| `supplement` | `contextual_user` only | After AGENTS.md |

Plugin context is thread-scoped — subagents automatically inherit it. Content is
read once at plugin load time. An entry may add optional `condition_shell`: use
syntax supported by the configured user shell (the example uses POSIX shell
syntax). Xkodr runs it from the thread working directory, before
that entry is first injected. Exit code `0` injects the entry; any nonzero exit,
launch failure, or a five-second timeout omits it. Standard input and output are
disabled, and the shell is non-login, so conditions must not rely on profile
initialization. Conditions are trusted plugin code and inherit Xkodr's process
environment. Because injected context is persistent, a later environment change
does not remove an entry already present in the thread history.

## Removed Upstream Functionality

The fork deliberately drops upstream features that only serve OpenAI-hosted
products (ChatGPT/Xkodr desktop apps, Xkodr Cloud, telemetry) or that the fork
owner does not use. During a fork upgrade, do not re-add these; drop the
upstream changes that touch them instead.

Removed crates (with their `ext/*` and `core-*` companions):
`analytics`, `backend-client`, `chatgpt`, `cli-doctor`, `cloud-config`,
`cloud-tasks`, `cloud-tasks-client`, `cloud-tasks-mock-client`,
`code-mode`, `code-mode-client`, `code-mode-host`, `code-mode-protocol`,
`xkodr-backend-openapi-models`, `connectors`, `core-connectors-runtime`,
`core-guardian-approval`, `core-mcp-openai-file`, `core-realtime`,
`core-realtime-context`, `external-agent-migration`, `feedback`,
`memories/read`, `memories/write`, `rollout-trace`, `tui-pet`, `tui-pet-ui`,
`v8-poc`, `windows-sandbox-rs`. The `sdk/python*`, `sdk/typescript`, and
`xkodr-cli` npm wrapper directories are gone.

Removed behavior:

- External agent config migration (`externalAgentConfig/*` app-server methods,
  TUI import flow, `/import`).
- Windows sandbox (`[windows]` config, `xkodr-windows-sandbox-setup` and
  `xkodr-command-runner` binaries, `windowsSandbox/*`, `/elevate-sandbox`,
  `/sandbox-read-root`). Windows now behaves as sandbox-disabled.
- Remote control and attestation (`xkodr app-server remote-control`,
  `--remote-control`, `remoteControl/*`, `attestation/generate`, daemon
  `settings.json`).
- Xkodr Cloud tasks (`xkodr cloud`, `xkodr apply`).
- Xkodr Apps/connectors (`app/*` methods, `/apps`, `[apps]` runtime,
  `apps_mcp_product_sku`, `include_apps_instructions`).
- Analytics (`[analytics]`, `--analytics-default-enabled`, all `track_*`
  event plumbing) and the Statsig OTEL exporter; `otel.metrics_exporter` now
  defaults to `none` and `"statsig"` no longer parses.
- `xkodr doctor`, rollout trace (`xkodr debug trace-reduce`), feedback upload
  (`feedback/upload`, `/feedback`, `[feedback]`), terminal pets (`/pets`,
  `[tui].pet*`).
- Memories (`[memories]`, `/memories`, `/memory-drop`, `/memory-update`,
  `memory/reset`, `thread/memoryMode/set`, `xkodr debug clear-memories`).
  The `threads.memory_mode` DB column and migrations are kept for replay
  compatibility.
- Guardian auto-review (`[auto_review]`, `approvals_reviewer`,
  `guardianWarning`, `item/autoApprovalReview/*`,
  `thread/approveGuardianDeniedAction`, `/auto-review`).
- Realtime conversation (`[realtime]`, `[audio]`, `experimental_realtime_*`,
  `thread/realtime/*`).
- ChatGPT backend client and cloud config (`account/usage/read`,
  `account/rateLimits/read`, `account/workspaceMessages/read`,
  `account/sendAddCreditsNudgeEmail`, `account/rateLimitResetCredit/consume`,
  `/usage`).
- Remote plugin sharing, tool suggest, and app plumbing (`plugin/share/*`,
  `plugin/skill/read`, `tool_suggest`). The `openai-curated-remote`
  marketplace is no longer registered; `plugin/read` and `plugin/install`
  require `marketplacePath`.
- Code mode and the embedded V8 runtime (`features.code_mode*`,
  `execute`/`wait` tools, `ToolExposure::DirectModelOnly`, the
  `xkodr-code-mode-host` binary, `third_party/v8`, the rusty_v8 Bazel layer
  and patches, `v8-canary`/`rusty-v8-release` workflows). `features.code_mode`,
  `code_mode_buffered_exec`, `code_mode_host`, `code_mode_only`, and
  `multi_agent_v2.non_code_mode_only` remain tolerated config keys; the
  `ToolMode` enum in `protocol` keeps its `code_mode*` variants for
  `models.json` compatibility. Every tool is exposed directly to the model.
  macOS signing entitlements no longer include
  `allow-unsigned-executable-memory`.

Upstream release workflows (`rust-release*.yml`,
`.github/dotslash-config.json`, `.github/actions/windows-code-sign`,
`.github/scripts/build-xkodr-package-archive.sh`) still reference the removed
Windows sandbox, code-mode host, and upstream installer files; the fork uses
its own release packaging instead. The upstream `scripts/install/install.sh`
and `install.ps1` are replaced by the Xkodr installer at
`scripts/install/install.sh`.

## Notes For Maintainers

- Refresh this file after rebasing `main` onto a newer upstream baseline.
- Feature and fix branches are short-lived staging or review branches. Do not
  maintain them as durable fork inventory once `main` contains their
  commits.
- Use behavior-level summaries rather than raw commit counts.
- Keep the selected `@` picker row visually distinct. The fork's expected
  selected-row background is `Color::Rgb(55, 60, 67)`.
