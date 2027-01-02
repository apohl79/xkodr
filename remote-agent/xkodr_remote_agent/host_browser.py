"""Session-scoped browser automation requests for native Host GUI panels."""

from collections import deque
from dataclasses import dataclass
import json
import math
import re
import threading
import time
import uuid
from urllib.parse import urlsplit

from .errors import BrokerError
from .host_outside_projects import OTHER_WORKSPACE


_ACTIONS = {
    "open", "open_on_session_host", "list", "navigate", "back", "forward", "reload", "snapshot",
    "evaluate", "click", "fill", "select", "scroll", "screenshot", "close",
    "frames", "inspect", "wait_for", "focus", "observe", "diagnostics",
    "pointer", "key", "type", "cdp", "cdp_events", "extensions",
    "downloads", "save_download", "set_presentation",
}
_MAX_PENDING = 32
_MAX_FALLBACK_PANELS = 256
_PROVIDER_FRESH_SECONDS = 15
_REMOTE_ACTIONS = {
    "list", "screenshot", "pointer", "key", "type", "navigate", "back", "forward",
    "reload", "close", "scroll", "user_type",
}
_MAX_POLL_SESSIONS = 128
_LEGACY_POLL = object()
_MAX_RESULT_BYTES = 6 * 1024 * 1024
_PANEL_ID = re.compile(
    r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\Z",
    re.IGNORECASE,
)


@dataclass(frozen=True)
class _Provider:
    seen: float
    local: bool
    threads: frozenset


class HostBrowser:
    def __init__(self, panels):
        self.panels = panels
        self.condition = threading.Condition(threading.RLock())
        self.pending = {}
        self.queues = {}
        self.poll_cursor = 0
        # Native desktop GUIs that can render panels for sessions they do not
        # show, keyed by (username, providerId). Only authenticated polls establish locality.
        self.providers = {}
        # Panels created on a provider on behalf of a session: panelId -> (threadId, providerId).
        self.fallback_panels = {}

    def placement(self, username, body):
        thread_id = body.get("threadId")
        if not isinstance(thread_id, str) or not 0 < len(thread_id) <= 1024:
            raise BrokerError.invalid_request("A session thread ID is required")
        guis = self.panels.session_guis
        with guis.lock:
            viewers = {
                local for entry in guis.entries.values() if entry["threadId"] == thread_id
                for local in entry.get("viewers", {}).values()
            }
        return {"result": {
            "localViewer": True in viewers,
            "remoteViewer": False in viewers,
            "localRenderer": self._provider(username, local_only=True) is not None,
        }}

    def command(self, account, body):
        thread_id, action, arguments, timeout = self._validate(body)
        provider_id = body.get("providerId")
        if provider_id is not None and (
            not isinstance(provider_id, str) or not _PANEL_ID.fullmatch(provider_id)
        ):
            raise BrokerError.invalid_request("Browser provider ID is invalid")
        if action == "open_on_session_host":
            provider_id = self._provider(account["username"], local_only=True)
            if provider_id is None:
                raise BrokerError.unavailable("No native desktop is connected locally on the session host")
            return self._provider_command(account, thread_id, "open", arguments, timeout, provider_id,
                                          local_only=True)
        if provider_id is not None:
            deadline = time.monotonic() + min(timeout, 5)
            with self.condition:
                while True:
                    self._prune_fallback()
                    match = next(
                        ((owner, info) for (owner, provider), info in self.providers.items()
                         if provider == provider_id and thread_id in info.threads),
                        None,
                    )
                    if match is not None:
                        owner, _ = match
                        break
                    remaining = deadline - time.monotonic()
                    if remaining <= 0:
                        raise BrokerError.unavailable(
                            "The desktop that started this turn is no longer connected to this session"
                        )
                    self.condition.wait(remaining)
            with self.panels.lock:
                session = self.panels.sessions.get((owner, thread_id))
                if session is None:
                    raise BrokerError.unavailable("The desktop that started this turn no longer has this session open")
                account = self.panels.auth.account(session["cookie"])
            self._session(account, thread_id)
        else:
            with self.panels.lock:
                candidates = [
                    session for (_, thread), session in self.panels.sessions.items()
                    if thread == thread_id and time.monotonic() - session.get("browserSeenAt", 0) <= 5
                ]
                owners = {session["username"] for session in candidates}
                if len(owners) > 1:
                    raise BrokerError.unavailable("The desktop that started this turn is unknown")
                if candidates:
                    account = self.panels.auth.account(candidates[0]["cookie"])
        panel_id = arguments.get("panelId")
        with self.condition:
            self._prune_fallback()
            placed = self.fallback_panels.get(panel_id)
        if action == "list":
            listed = self._provider_list(
                thread_id, self._session_providers(thread_id), include_native=True,
                viewer_id=provider_id,
            )
            return {"result": listed}
        if panel_id is not None:
            if placed is None or placed[0] != thread_id:
                self._provider_list(
                    thread_id, self._session_providers(thread_id), include_native=True
                )
                with self.condition:
                    placed = self.fallback_panels.get(panel_id)
            if placed is None or placed[0] != thread_id:
                raise BrokerError.not_found("Website panel is closed or missing")
            result = self._provider_command(account, thread_id, action, arguments, timeout, placed[1])
            if action == "set_presentation" and provider_id != placed[1]:
                listed = self._provider_list(
                    thread_id, self._session_providers(thread_id), include_native=True,
                    viewer_id=provider_id,
                )
                result["result"]["visible"] = next(
                    (panel["visible"] for panel in listed if panel["panelId"] == panel_id), False
                )
            return result
        if provider_id is None:
            providers = self._session_providers(thread_id)
            if not providers:
                with self.condition:
                    self._prune_fallback()
                    providers = sorted(
                        provider for owner, provider in self.providers if owner == account["username"]
                    )
            if len(providers) > 1:
                raise BrokerError.unavailable("The desktop that started this turn is unknown")
            provider_id = providers[0] if providers else None
        if provider_id is None:
            raise BrokerError.unavailable("No native desktop is connected")
        return self._provider_command(account, thread_id, action, arguments, timeout, provider_id)

    def remote(self, account, workspace_id, project_name, thread_id, body):
        """Let a viewer GUI that opened this session drive its fallback panels."""
        action = body.get("command")
        if action not in _REMOTE_ACTIONS:
            raise BrokerError.invalid_request("Unsupported remote panel action")
        self._session(account, thread_id, workspace_id, project_name)
        arguments = body.get("arguments", {})
        _, _, arguments, timeout = self._validate({
            "threadId": thread_id, "command": "type" if action == "user_type" else action,
            "arguments": arguments, "timeout": 15,
        })
        if action == "screenshot":
            arguments = {**arguments, "includeFocus": True}
        with self.condition:
            self._prune_fallback()
            placed = self.fallback_panels.get(arguments.get("panelId"))
            providers = self._session_providers(thread_id)
        if action == "list":
            return {"result": self._provider_list(thread_id, providers)}
        if placed is None or placed[0] != thread_id:
            raise BrokerError.not_found("Remote panel is closed or missing")
        return self._provider_command(None, thread_id, action, arguments, timeout, placed[1])

    def _prune_fallback(self):
        now = time.monotonic()
        for key, provider in list(self.providers.items()):
            if now - provider.seen > _PROVIDER_FRESH_SECONDS:
                del self.providers[key]
        live = {provider for _, provider in self.providers}
        for panel_id, (_, provider) in list(self.fallback_panels.items()):
            if provider not in live:
                del self.fallback_panels[panel_id]

    def _session_providers(self, thread_id):
        with self.condition:
            self._prune_fallback()
            placed = {provider for thread, provider in self.fallback_panels.values() if thread == thread_id}
            return sorted(
                provider for (owner, provider), info in self.providers.items()
                if thread_id in info.threads or provider in placed
            )

    def _provider(self, username, *, local_only=False):
        with self.condition:
            self._prune_fallback()
            fresh = [
                (info.seen, provider) for (owner, provider), info in self.providers.items()
                if owner == username and (not local_only or info.local)
            ]
        return max(fresh)[1] if fresh else None

    def _provider_account(self, provider_id):
        with self.condition:
            self._prune_fallback()
            for username, provider in self.providers:
                if provider == provider_id:
                    return username
        raise BrokerError.unavailable("The desktop rendering this panel is no longer connected")

    def _provider_command(self, account, thread_id, action, arguments, timeout, provider_id,
                          *, local_only=False):
        username = self._provider_account(provider_id)
        result = self._submit(
            {"username": username}, thread_id, action, arguments, timeout,
            (username, f"\0{provider_id}"), "", "", fallback=True, local_only=local_only,
        )
        value = result.get("result")
        with self.condition:
            if action == "open" and isinstance(value, dict) and _PANEL_ID.fullmatch(str(value.get("panelId"))):
                if len(self.fallback_panels) >= _MAX_FALLBACK_PANELS:
                    raise BrokerError.limit_exceeded("Too many fallback panels")
                self.fallback_panels[value["panelId"]] = (thread_id, provider_id)
            elif action == "close":
                self.fallback_panels.pop(arguments.get("panelId"), None)
        return result

    def _provider_list(self, thread_id, provider_ids, *, include_native=False, viewer_id=None):
        panels = []
        views = {}
        for provider_id in provider_ids:
            try:
                username = self._provider_account(provider_id)
                listed = self._submit(
                    {"username": username}, thread_id, "list", {"includeNative": include_native}, 15,
                    (username, f"\0{provider_id}"), "", "", fallback=True,
                )["result"] or []
            except BrokerError as error:
                if include_native:
                    raise BrokerError.unavailable("A desktop with session panels is unavailable") from error
                continue
            with self.condition:
                if include_native:
                    for panel_id, (thread, provider) in list(self.fallback_panels.items()):
                        if (thread, provider) == (thread_id, provider_id):
                            del self.fallback_panels[panel_id]
                for panel in listed:
                    if _PANEL_ID.fullmatch(str(panel.get("panelId"))):
                        if panel.get("remoteView") is True:
                            if provider_id == viewer_id:
                                views[panel["panelId"]] = panel.get("visible") is True
                            continue
                        self.fallback_panels[panel["panelId"]] = (thread_id, provider_id)
                        panels.append({**panel, "remote": True, "providerId": provider_id})
        if include_native:
            for panel in panels:
                if panel["providerId"] != viewer_id:
                    panel["visible"] = views.get(panel["panelId"], False)
        return panels

    def _submit(self, account, thread_id, action, arguments, timeout, owner,
                workspace_id, project_name, fallback=False, *, local_only=False):
        request_id = str(uuid.uuid4())
        request = {
            "requestId": request_id,
            "threadId": thread_id,
            "username": account["username"],
            "owner": owner,
            "workspaceId": workspace_id,
            "projectName": project_name,
            "action": action,
            "arguments": arguments,
            "timeout": timeout,
            "fallback": fallback,
            "localOnly": local_only,
            "event": threading.Event(),
        }
        with self.condition:
            if len(self.pending) >= _MAX_PENDING:
                raise BrokerError.limit_exceeded("Too many browser requests are pending")
            self.pending[request_id] = request
            self.queues.setdefault(owner, deque()).append(request_id)
            self.condition.notify_all()

        if not request["event"].wait(timeout):
            with self.condition:
                self.pending.pop(request_id, None)
                queue = self.queues.get(owner)
                if queue is not None:
                    try:
                        queue.remove(request_id)
                    except ValueError:
                        pass
                    if not queue:
                        self.queues.pop(owner, None)
            raise BrokerError.unavailable(
                "Browser request timed out; keep its session open in the native Host GUI"
            )
        with self.condition:
            self.pending.pop(request_id, None)
        if request.get("error"):
            raise BrokerError.invalid_request(request["error"])
        return {"result": request.get("result")}

    def poll(self, account, workspace_id, project_name, thread_id, sessions=_LEGACY_POLL,
             provider_id=None, *, local=False):
        registrations = [{
            "workspaceId": workspace_id,
            "projectName": project_name,
            "threadId": thread_id,
        }] if sessions is _LEGACY_POLL else sessions
        if provider_id is not None and not (
            isinstance(provider_id, str) and _PANEL_ID.fullmatch(provider_id)
        ):
            raise BrokerError.invalid_request("Browser provider ID is invalid")
        if not isinstance(registrations, list) or not (
            provider_id is not None and not registrations
            or 1 <= len(registrations) <= _MAX_POLL_SESSIONS
        ):
            raise BrokerError.invalid_request("Browser poll requires between 1 and 128 sessions")
        with self.panels.lock:
            registered = {}
            for registration in registrations:
                if not isinstance(registration, dict) or any(
                    not isinstance(registration.get(key), str)
                    or not 0 < len(registration[key]) <= 1024
                    for key in ("workspaceId", "projectName", "threadId")
                ):
                    raise BrokerError.invalid_request("Browser poll session is invalid")
                if account["role"] != "admin" and registration["workspaceId"] == OTHER_WORKSPACE:
                    raise BrokerError.unauthorized("Workspace access denied")
                if (
                    sessions is not _LEGACY_POLL
                    and (account["username"], registration["threadId"]) not in self.panels.sessions
                ):
                    continue
                session = self._session(
                    account, registration["threadId"],
                    registration["workspaceId"], registration["projectName"],
                )
                registered[(account["username"], registration["threadId"])] = session
            seen_at = time.monotonic()
            for session in registered.values():
                session["browserSeenAt"] = seen_at
        owners = list(registered)
        if provider_id is not None:
            with self.condition:
                self._prune_fallback()
                key = (account["username"], provider_id)
                if any(
                    existing == provider_id and (owner != key[0] or info.local != local)
                    for (owner, existing), info in self.providers.items()
                ):
                    raise BrokerError.unauthorized("Browser provider connection changed")
                self.providers[key] = _Provider(
                    seen_at, local, frozenset(thread for _, thread in registered)
                )
                self.condition.notify_all()
            owners.append((account["username"], f"\0{provider_id}"))
        deadline = time.monotonic() + 2
        with self.condition:
            while True:
                for offset in range(len(owners)):
                    index = (self.poll_cursor + offset) % len(owners)
                    owner = owners[index]
                    queue = self.queues.get(owner)
                    while queue:
                        request = self.pending.get(queue[0])
                        if request is not None and request["localOnly"] and not local:
                            break
                        queue.popleft()
                        if request is not None:
                            self.poll_cursor = (index + 1) % len(owners)
                            request["delivered"] = True
                            return {
                                "command": {
                                    key: request[key]
                                    for key in (
                                        "requestId", "threadId", "workspaceId",
                                        "projectName", "action", "arguments", "timeout",
                                        "fallback",
                                    )
                                }
                            }
                    if not queue:
                        self.queues.pop(owner, None)
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    return {"command": None}
                self.condition.wait(remaining)

    def complete(self, account, workspace_id, project_name, thread_id, body):
        provider_id = body.get("providerId")
        if provider_id is None:
            session = self._session(account, thread_id, workspace_id, project_name)
            with self.panels.lock:
                session["browserSeenAt"] = time.monotonic()
        elif not isinstance(provider_id, str) or not _PANEL_ID.fullmatch(provider_id):
            raise BrokerError.invalid_request("Browser provider ID is invalid")
        request_id = body.get("requestId")
        if not isinstance(request_id, str) or not _PANEL_ID.fullmatch(request_id):
            raise BrokerError.invalid_request("A valid browser request ID is required")
        result = body.get("result")
        error = body.get("error")
        if error is not None and (not isinstance(error, str) or len(error.encode()) > 2048):
            raise BrokerError.invalid_request("Browser error is invalid or too large")
        try:
            result_size = len(json.dumps(result, allow_nan=False).encode())
        except (TypeError, ValueError) as cause:
            raise BrokerError.invalid_request("Browser result is not valid JSON") from cause
        if result_size > _MAX_RESULT_BYTES:
            raise BrokerError.limit_exceeded("Browser result exceeds 6 MiB")

        owner = (
            (account["username"], thread_id) if provider_id is None
            else (account["username"], f"\0{provider_id}")
        )
        with self.condition:
            request = self.pending.get(request_id)
            if request is None or request["owner"] != owner:
                raise BrokerError.not_found("Browser request is no longer pending")
            request["result"] = result
            request["error"] = error
            request["event"].set()
            self.condition.notify_all()
        return {"ok": True}

    def _session(self, account, thread_id, workspace_id=None, project_name=None):
        if not isinstance(thread_id, str) or not thread_id or len(thread_id) > 1024:
            raise BrokerError.invalid_request("A session thread ID is required")
        with self.panels.lock:
            session = self.panels.sessions.get((account["username"], thread_id))
            if session is None:
                raise BrokerError.unavailable(
                    "Open the target session in the native Host GUI first"
                )
            workspace_id = session["workspaceId"] if workspace_id is None else workspace_id
            project_name = session["projectName"] if project_name is None else project_name
            self.panels._session(account, workspace_id, project_name, thread_id)
            return session

    @staticmethod
    def _validate(body):
        thread_id = body.get("threadId")
        action = body.get("command")
        arguments = body.get("arguments", {})
        timeout = body.get("timeout", 30)
        if not isinstance(thread_id, str) or not thread_id or len(thread_id) > 1024:
            raise BrokerError.invalid_request("A session thread ID is required")
        if not isinstance(action, str) or action not in _ACTIONS:
            raise BrokerError.invalid_request("Unsupported browser action")
        if not isinstance(arguments, dict):
            raise BrokerError.invalid_request("Browser arguments must be a JSON object")
        if (
            isinstance(timeout, bool)
            or not isinstance(timeout, (int, float))
            or not math.isfinite(timeout)
            or not 1 <= timeout <= 120
        ):
            raise BrokerError.invalid_request("Browser timeout must be between 1 and 120 seconds")

        if action not in ("open", "open_on_session_host", "list", "extensions"):
            panel_id = arguments.get("panelId")
            if not isinstance(panel_id, str) or not _PANEL_ID.fullmatch(panel_id):
                raise BrokerError.invalid_request("A valid website panelId is required")
        if action in ("open", "open_on_session_host", "navigate"):
            url = arguments.get("url")
            if not isinstance(url, str) or len(url.encode()) > 16_384:
                raise BrokerError.invalid_request("A bounded website URL is required")
            parsed = urlsplit(url)
            if (
                parsed.scheme.lower() not in {"http", "https"}
                or not parsed.hostname
                or parsed.username is not None
                or parsed.password is not None
            ):
                raise BrokerError.invalid_request("Only HTTP and HTTPS website URLs are allowed")
        if action == "screenshot" and arguments.get("format", "png") not in ("png", "jpeg"):
            raise BrokerError.invalid_request("Screenshot format must be png or jpeg")
        if action == "set_presentation" and "presentation" not in arguments:
            raise BrokerError.invalid_request("Browser presentation is required")
        if "presentation" in arguments and arguments["presentation"] not in (
            "foreground", "background",
        ):
            raise BrokerError.invalid_request("Browser presentation must be foreground or background")
        if action == "save_download":
            download_id = arguments.get("downloadId")
            if not isinstance(download_id, str) or not _PANEL_ID.fullmatch(download_id):
                raise BrokerError.invalid_request("A valid downloadId is required")
            offset = arguments.get("offset", 0)
            if type(offset) is not int or not 0 <= offset <= 32 * 1024 * 1024:
                raise BrokerError.invalid_request("Invalid download offset")
        if action == "evaluate":
            script = arguments.get("script")
            if not isinstance(script, str) or len(script.encode()) > 32 * 1024:
                raise BrokerError.invalid_request("Browser script is missing or exceeds 32 KiB")
        if action in ("cdp", "cdp_events"):
            method = arguments.get("method")
            if (action == "cdp" or method is not None) and (
                not isinstance(method, str) or not re.fullmatch(r"[A-Za-z]+\.[A-Za-z]+", method)
                or len(method) > 128
            ):
                raise BrokerError.invalid_request("A bounded DevTools method is required")
            if not isinstance(arguments.get("params", {}), dict):
                raise BrokerError.invalid_request("DevTools params must be an object")
            session_id = arguments.get("sessionId")
            if session_id is not None and (not isinstance(session_id, str) or not 0 < len(session_id) <= 128):
                raise BrokerError.invalid_request("Invalid DevTools session ID")
            result_path = arguments.get("resultPath", [])
            if not isinstance(result_path, list) or len(result_path) > 8 or any(
                not isinstance(key, str) or len(key) > 128 for key in result_path
            ):
                raise BrokerError.invalid_request("Invalid DevTools result path")
        frame_path = arguments.get("framePath", [])
        if (
            not isinstance(frame_path, list) or len(frame_path) > 8
            or any(not isinstance(item, str) or not 0 < len(item.encode()) <= 1024 for item in frame_path)
        ):
            raise BrokerError.invalid_request("framePath must contain at most 8 bounded CSS selectors")
        if action in ("click", "fill", "select", "inspect", "focus"):
            selector = arguments.get("selector")
            if not isinstance(selector, str) or not 0 < len(selector.encode()) <= 4096:
                raise BrokerError.invalid_request("A bounded CSS selector is required")
        if action in ("snapshot", "wait_for", "scroll") and "selector" in arguments:
            selector = arguments["selector"]
            if not isinstance(selector, str) or not 0 < len(selector.encode()) <= 4096:
                raise BrokerError.invalid_request("A bounded CSS selector is required")
        for name, minimum, maximum in (
            ("offset", 0, 2**53 - 1 if action in ("cdp", "save_download") else 10000),
            ("limit", 1, 4096 if action == "cdp" else 8 if action == "cdp_events" else 12),
            ("after", 0, 2**53 - 1), ("textLimit", 0, 3000),
            ("timeoutMs", 100, 15000), ("id", 1, 2**53 - 1),
        ):
            if name in arguments:
                value = arguments[name]
                if type(value) is not int or not minimum <= value <= maximum:
                    raise BrokerError.invalid_request(f"Browser {name} must be between {minimum} and {maximum}")
        for name in ("enabled", "captureBodies"):
            if name in arguments and not isinstance(arguments[name], bool):
                raise BrokerError.invalid_request(f"Browser {name} must be boolean")
        for name, choices in (
            ("state", ("attached", "visible", "hidden")),
            ("kind", ("console", "network", "resources")),
        ):
            if name in arguments and arguments[name] not in choices:
                raise BrokerError.invalid_request(f"Browser {name} is invalid")
        if "text" in arguments and (
            not isinstance(arguments["text"], str)
            or len(arguments["text"].encode()) > (4096 if action == "type" else 1024)
        ):
            raise BrokerError.invalid_request("Browser text is invalid or too large")
        if action == "type" and not isinstance(arguments.get("text"), str):
            raise BrokerError.invalid_request("Text is required")
        if action == "key":
            key = arguments.get("key")
            named = {
                "Enter", "Tab", "Escape", "Backspace", "Delete", "ArrowUp", "ArrowDown",
                "ArrowLeft", "ArrowRight", "Home", "End", "PageUp", "PageDown",
            }
            if not isinstance(key, str) or not (
                key in named or len(key) == 1 and 32 <= ord(key) <= 126
            ):
                raise BrokerError.invalid_request("Unsupported native key")
            modifiers = arguments.get("modifiers", [])
            if not isinstance(modifiers, list) or len(modifiers) > 4 or any(
                item not in ("shift", "control", "alt", "meta") for item in modifiers
            ):
                raise BrokerError.invalid_request("Unsupported key modifiers")
        if action == "pointer":
            if arguments.get("event") not in ("move", "down", "up", "click"):
                raise BrokerError.invalid_request("Unsupported pointer event")
            for name in ("x", "y"):
                value = arguments.get(name)
                if isinstance(value, bool) or not isinstance(value, (int, float)) or not math.isfinite(value) or not 0 <= value <= 100_000:
                    raise BrokerError.invalid_request("Pointer coordinates are invalid")
        if action == "fill":
            value = arguments.get("value")
            if not isinstance(value, str) or len(value.encode()) > 8192:
                raise BrokerError.invalid_request("Fill value is invalid or exceeds 8 KiB")
        if action == "select":
            value = arguments.get("value")
            if not isinstance(value, str) or len(value.encode()) > 4096:
                raise BrokerError.invalid_request("Select value is invalid or exceeds 4 KiB")
        if action == "scroll":
            selector = arguments.get("selector")
            if selector is not None and (
                not isinstance(selector, str) or len(selector.encode()) > 4096
            ):
                raise BrokerError.invalid_request("Scroll selector is invalid or too large")
            for key in ("x", "y"):
                value = arguments.get(key, 0)
                if (
                    isinstance(value, bool)
                    or not isinstance(value, (int, float))
                    or not math.isfinite(value)
                    or abs(value) > 100_000
                ):
                    raise BrokerError.invalid_request(f"Scroll offset {key} is invalid")
        return thread_id, action, arguments, float(timeout)
