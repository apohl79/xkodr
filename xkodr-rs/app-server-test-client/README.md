# App Server Test Client
Quickstart for running and hitting `xkodr app-server`.

## Quickstart

Run from `<reporoot>/xkodr-rs`.

```bash
# 1) Build debug xkodr binary
cargo build -p xkodr-cli --bin xkodr

# 2) Start websocket app-server in background
cargo run -p xkodr-app-server-test-client -- \
  --xkodr-bin ./target/debug/xkodr \
  serve --listen ws://127.0.0.1:4222 --kill

# 3) Call app-server (defaults to ws://127.0.0.1:4222)
cargo run -p xkodr-app-server-test-client -- model-list
```

`send-message` and `send-message-v2` handle `request_user_input` server requests interactively.
When Xkodr asks a question, choose a numbered option (or `o` for a free-form answer when offered)
and the client will send the response and continue streaming the same turn.

## Testing Xkodr-managed Amazon Bedrock login

`test-login --amazon-bedrock` initializes the experimental app-server API, sends an
`account/login/start` request with an Amazon Bedrock API key, and waits for the
`account/login/completed` and `account/updated` notifications. Login replaces the current primary
credential and sets `model_provider = "amazon-bedrock"`, so use an isolated `XKODR_HOME` when
testing.

```bash
export XKODR_HOME="$(mktemp -d)"
printf 'cli_auth_credentials_store = "file"\n' > "$XKODR_HOME/config.toml"

cargo build -p xkodr-cli --bin xkodr
cargo run -p xkodr-app-server-test-client -- \
  --xkodr-bin ./target/debug/xkodr \
  test-login \
  --amazon-bedrock \
  --api-key "<BEDROCK_API_KEY>" \
  --region us-west-2
```

The test client redacts `apiKey` from its outbound request log. After login, start a fresh Xkodr
process with the same `XKODR_HOME` to verify that it uses the persisted managed credential.

## Testing logout

`test-logout` initializes the app-server, sends an `account/logout` request, and waits for the
resulting `account/updated` notification. It uses the active `XKODR_HOME`, so point it at an
isolated directory when testing credential cleanup.

```bash
cargo run -p xkodr-app-server-test-client -- \
  --xkodr-bin ./target/debug/xkodr \
  test-logout
```

## Watching Raw Inbound Traffic

Initialize a connection, then print every inbound JSON-RPC message until you stop it with
`Ctrl+C`:

```bash
cargo run -p xkodr-app-server-test-client -- watch
```

## Testing Thread Rejoin Behavior

Build and start an app server using commands above. The app-server log is written to `/tmp/xkodr-app-server-test-client/app-server.log`

### 1) Get a thread id

Create at least one thread, then list threads:

```bash
cargo run -p xkodr-app-server-test-client -- send-message-v2 "seed thread for rejoin test"
cargo run -p xkodr-app-server-test-client -- thread-list --limit 5
```

Copy a thread id from the `thread-list` output.

### 2) Rejoin while a turn is in progress (two terminals)

Terminal A:

```bash
cargo run --bin xkodr-app-server-test-client -- \
  resume-message-v2 <THREAD_ID> "respond with thorough docs on the rust core"
```

Terminal B (while Terminal A is still streaming):

```bash
cargo run --bin xkodr-app-server-test-client -- thread-resume <THREAD_ID>
```
