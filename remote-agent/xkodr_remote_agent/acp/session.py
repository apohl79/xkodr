"""Per-session state and shared-app-server operations for the ACP adapter."""

from __future__ import annotations

from dataclasses import dataclass, field
import os
import queue
import threading
from typing import Any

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
        loaded = _loaded_mcp_names(app, session.id)
        missing = sorted(set(session.mcp) - loaded)
        if missing:
            raise AcpError(
                -32000,
                "the shared app-server already loaded this thread without the requested "
                f"MCP servers {missing}; session-scoped MCP cannot be attached to a live "
                "thread (retry after the thread unloads or start a new session)",
            )


def _loaded_mcp_names(app: AppServerClient, thread_id: str) -> set[str]:
    names: set[str] = set()
    cursor: str | None = None
    while True:
        params: dict[str, Any] = {"threadId": thread_id, "detail": "toolsAndAuthOnly"}
        if cursor:
            params["cursor"] = cursor
        result = app.request("mcpServerStatus/list", params)
        names.update(entry["name"] for entry in result.get("data", []))
        cursor = result.get("nextCursor")
        if not cursor:
            return names
