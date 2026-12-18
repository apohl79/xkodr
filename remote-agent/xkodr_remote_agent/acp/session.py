"""Per-session state and shared-app-server operations for the ACP adapter."""

from __future__ import annotations

from dataclasses import dataclass, field
import os
import queue
import threading
import time
from typing import Any

from scripts.session_script_sdk import RpcError

from .appserver import AppServerClient
from .mapping import sandbox_matches


class AcpError(Exception):
    """A JSON-RPC error to return to the ACP client."""

    def __init__(self, code: int, message: str) -> None:
        super().__init__(message)
        self.code = code
        self.message = message


@dataclass(frozen=True)
class Options:
    model: str | None = None
    provider: str | None = None
    approval_policy: str | None = None
    sandbox: str | None = None
    config: dict[str, Any] = field(default_factory=dict)
    role_instructions: str | None = None


@dataclass
class Run:
    events: "queue.Queue[dict[str, Any]]" = field(default_factory=queue.Queue)
    cancel: threading.Event = field(default_factory=threading.Event)
    turn_id: str | None = None
    pending: set["PendingApproval"] = field(default_factory=set)


class PendingApproval:
    def __init__(self) -> None:
        self.cancelled = threading.Event()


@dataclass
class Session:
    id: str
    cwd: str
    mcp: dict[str, Any]
    model: str
    provider: str
    lock: threading.Lock = field(default_factory=threading.Lock)
    run: Run | None = None
    pending_prompts: int = 0
    cancel_early: bool = False


def thread_params(options: Options, session_cwd: str, mcp: dict[str, Any]) -> dict[str, Any]:
    params: dict[str, Any] = {"cwd": session_cwd}
    config = {**options.config, **({"mcp_servers": mcp} if mcp else {})}
    if config:
        params["config"] = config
    if options.approval_policy:
        params["approvalPolicy"] = options.approval_policy
    if options.sandbox:
        params["sandbox"] = options.sandbox
    return params


def native_thread_meta(thread: dict[str, Any]) -> dict[str, Any]:
    path = thread.get("path")
    return {
        "threadId": thread["id"],
        "ephemeral": thread.get("ephemeral", False),
        "rolloutPath": path,
        "rolloutPresent": bool(path) and os.path.isfile(path),
    }


def authority_meta(options: Options, response: dict[str, Any]) -> dict[str, Any]:
    """Report the effective authority; ACP approval is not an OS sandbox."""
    return {
        "approvalPolicy": response.get("approvalPolicy"),
        "sandbox": response.get("sandbox"),
        "requestedApprovalPolicy": options.approval_policy,
        "requestedSandbox": options.sandbox,
        "enforcedBy": "app-server",
    }


def verify_response(
    app: AppServerClient,
    options: Options,
    session: Session,
    response: dict[str, Any],
) -> None:
    """Fail closed when the server's effective route, authority or MCP differs."""
    if (response.get("model"), response.get("modelProvider")) != (
        session.model,
        session.provider,
    ):
        raise AcpError(
            -32000,
            "Xkodr thread route "
            f"{response.get('modelProvider')}/{response.get('model')} differs from the "
            f"required {session.provider}/{session.model}",
        )
    if options.approval_policy and response.get("approvalPolicy") != options.approval_policy:
        raise AcpError(
            -32000,
            f"Xkodr thread approval policy {response.get('approvalPolicy')!r} differs "
            f"from the requested {options.approval_policy!r}",
        )
    if not sandbox_matches(options.sandbox, response.get("sandbox")):
        raise AcpError(
            -32000,
            f"Xkodr thread sandbox {response.get('sandbox')!r} differs from the "
            f"requested {options.sandbox!r}",
        )
    if session.mcp:
        attach_mcp(app, session)


def attach_mcp(app: AppServerClient, session: Session) -> list[dict[str, Any]]:
    """Attach the session's MCP servers to its live thread (no global config change).

    The server rejects a name that is already configured differently. A
    `pending` server takes effect when the next turn starts; `confirm_mcp_live`
    checks that before the model result is accepted.
    """
    try:
        return app.request(
            "thread/mcpServers/attach",
            {"threadId": session.id, "mcpServers": session.mcp},
        )["servers"]
    except RpcError as error:
        raise AcpError(-32000, f"cannot attach session MCP servers: {error}") from error


def confirm_mcp_live(
    app: AppServerClient, session: Session, timeout: float, cancel: threading.Event
) -> None:
    """Fail unless the running thread uses exactly the requested MCP servers."""
    deadline = time.monotonic() + timeout
    while True:
        servers = attach_mcp(app, session)
        if cancel.is_set() or all(server["state"] == "live" for server in servers):
            return
        if time.monotonic() > deadline:
            raise AcpError(-32000, "the thread did not start the requested MCP servers")
        time.sleep(0.25)
