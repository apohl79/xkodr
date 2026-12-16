"""Pure mappings between ACP payloads and Xkodr app-server v2 payloads."""

from __future__ import annotations

from typing import Any

SANDBOX_POLICY_TYPES = {
    "read-only": "readOnly",
    "workspace-write": "workspaceWrite",
    "danger-full-access": "dangerFullAccess",
}

_TOOL_STATUS = {
    "inProgress": "in_progress",
    "completed": "completed",
    "failed": "failed",
    "declined": "failed",
}


class MappingError(ValueError):
    """The ACP request cannot be represented without loss."""


def mcp_servers_to_config(servers: list[dict[str, Any]]) -> dict[str, Any]:
    """Map ACP stdio/http MCP servers to the app-server `mcp_servers` config."""
    mapped: dict[str, Any] = {}
    for server in servers:
        name = server.get("name")
        if not isinstance(name, str) or not name or name in mapped:
            raise MappingError("ACP MCP server names must be unique and non-empty")
        transport = server.get("type", "stdio" if "command" in server else None)
        if transport == "http":
            mapped[name] = {
                "url": server["url"],
                "http_headers": {h["name"]: h["value"] for h in server.get("headers", [])},
            }
        elif transport == "stdio":
            mapped[name] = {
                "command": server["command"],
                "args": list(server.get("args", [])),
                "env": {e["name"]: e["value"] for e in server.get("env", [])},
            }
        else:
            raise MappingError("Xkodr supports only stdio and HTTP MCP servers")
    return mapped


def prompt_to_input(blocks: list[dict[str, Any]]) -> list[dict[str, Any]]:
    items: list[dict[str, Any]] = []
    for block in blocks:
        kind = block.get("type")
        if kind == "text":
            text = block["text"]
        elif kind == "resource_link":
            text = f"{block['name']} ({block['uri']})"
        else:
            raise MappingError(
                "Xkodr ACP supports only text and resource_link prompt content"
            )
        items.append({"type": "text", "text": text, "text_elements": []})
    return items


def sandbox_matches(requested: str | None, policy: Any) -> bool:
    if requested is None:
        return True
    return isinstance(policy, dict) and policy.get("type") == SANDBOX_POLICY_TYPES[requested]


def _text_chunk(update: str, item_id: str, text: str) -> dict[str, Any]:
    return {
        "sessionUpdate": update,
        "content": {"type": "text", "text": text},
        "messageId": item_id,
    }


def tool_view(item: dict[str, Any]) -> dict[str, Any] | None:
    """Return ACP tool-call fields for a ThreadItem, or None for non-tools."""
    kind = item.get("type")
    status = _TOOL_STATUS.get(item.get("status"), "pending")
    if kind == "commandExecution":
        output = item.get("aggregatedOutput")
        return {
            "toolCallId": item["id"],
            "title": item["command"],
            "kind": "execute",
            "status": status,
            "rawInput": {"command": item["command"], "cwd": item.get("cwd")},
            "rawOutput": None
            if output is None
            else {"output": output, "exitCode": item.get("exitCode")},
        }
    if kind == "mcpToolCall":
        return {
            "toolCallId": item["id"],
            "title": f"{item['server']}: {item['tool']}",
            "kind": "other",
            "status": status,
            "rawInput": item.get("arguments"),
            "rawOutput": item.get("result") or item.get("error"),
        }
    if kind == "dynamicToolCall":
        return {
            "toolCallId": item["id"],
            "title": item["tool"],
            "kind": "other",
            "status": status,
            "rawInput": item.get("arguments"),
            "rawOutput": {
                "success": item.get("success"),
                "content": item.get("contentItems"),
            },
        }
    if kind == "fileChange":
        return {
            "toolCallId": item["id"],
            "title": "Apply file changes",
            "kind": "edit",
            "status": status,
            "rawInput": {"changes": item.get("changes")},
            "rawOutput": None,
        }
    return None


def item_started_update(item: dict[str, Any]) -> dict[str, Any] | None:
    view = tool_view(item)
    return None if view is None else {"sessionUpdate": "tool_call", **view}


def item_completed_update(item: dict[str, Any]) -> dict[str, Any] | None:
    view = tool_view(item)
    if view is None:
        return None
    view.pop("rawInput")
    return {"sessionUpdate": "tool_call_update", **view}


def replay_updates(item: dict[str, Any]) -> list[dict[str, Any]]:
    """Map one stored ThreadItem to ACP history updates for session/load."""
    kind = item.get("type")
    if kind == "userMessage":
        return [
            _text_chunk("user_message_chunk", item["id"], part["text"])
            for part in item.get("content", [])
            if part.get("type") == "text"
        ]
    if kind == "agentMessage":
        return [_text_chunk("agent_message_chunk", item["id"], item["text"])]
    if kind == "reasoning":
        return [
            _text_chunk("agent_thought_chunk", item["id"], text)
            for text in item.get("summary", [])
        ]
    update = item_started_update(item)
    return [] if update is None else [update]


def notification_update(
    method: str, params: dict[str, Any], *, plan_supported: bool
) -> dict[str, Any] | None:
    """Map a live app-server notification to an ACP session update."""
    if method == "item/agentMessage/delta":
        return _text_chunk("agent_message_chunk", params["itemId"], params["delta"])
    if method in ("item/reasoning/summaryTextDelta", "item/reasoning/textDelta"):
        return _text_chunk("agent_thought_chunk", params["itemId"], params["delta"])
    if method == "turn/plan/updated" and plan_supported:
        return {
            "sessionUpdate": "plan",
            "entries": [
                {
                    "content": step["step"],
                    "priority": "medium",
                    "status": {"inProgress": "in_progress"}.get(
                        step["status"], step["status"]
                    ),
                }
                for step in params.get("plan", [])
            ],
        }
    if method == "item/started":
        return item_started_update(params["item"])
    if method == "item/completed":
        return item_completed_update(params["item"])
    if method == "thread/tokenUsage/updated":
        usage = params["tokenUsage"]
        return {
            "sessionUpdate": "usage_update",
            "used": max(int(usage["total"]["totalTokens"]), 0),
            "size": max(int(usage.get("modelContextWindow") or 0), 0),
            "_meta": {
                "xkodr/tokenUsage": {"total": usage["total"], "last": usage["last"]}
            },
        }
    return None


def approval_request(method: str, params: dict[str, Any]) -> dict[str, Any] | None:
    """Return the ACP permission tool call for an app-server approval request."""
    if method == "item/commandExecution/requestApproval":
        return {
            "toolCallId": params["itemId"],
            "title": params.get("command") or "Run command",
            "kind": "execute",
            "status": "pending",
            "rawInput": {"command": params.get("command"), "cwd": params.get("cwd")},
        }
    if method == "item/fileChange/requestApproval":
        return {
            "toolCallId": params["itemId"],
            "title": "Apply file changes",
            "kind": "edit",
            "status": "pending",
            "rawInput": {"reason": params.get("reason"), "grantRoot": params.get("grantRoot")},
        }
    if method == "mcpServer/elicitation/request":
        schema = params.get("requestedSchema") or {}
        if params.get("mode") != "form" or schema.get("properties"):
            return None  # a real form needs user input that ACP cannot carry
        return {
            "toolCallId": f"mcp-approval-{params.get('turnId')}-{params.get('serverName')}",
            "title": params.get("message") or f"Call MCP tool on {params.get('serverName')}",
            "kind": "other",
            "status": "pending",
            "rawInput": {"server": params.get("serverName")},
        }
    return None


PERMISSION_OPTIONS = [
    {"optionId": "allow-once", "name": "Allow once", "kind": "allow_once"},
    {"optionId": "allow-always", "name": "Allow for session", "kind": "allow_always"},
    {"optionId": "reject-once", "name": "Reject", "kind": "reject_once"},
]


def approval_response(method: str, outcome: dict[str, Any] | None) -> dict[str, Any]:
    """Map an ACP permission outcome to the app-server approval response."""
    if not outcome or outcome.get("outcome") == "cancelled":
        decision = "cancel"
    else:
        option = outcome.get("optionId")
        decision = {"allow-once": "accept", "allow-always": "acceptForSession"}.get(
            option, "decline"
        )
    if method == "mcpServer/elicitation/request":
        action = "accept" if decision == "acceptForSession" else decision
        return {"action": action, "content": None}
    return {"decision": decision}
