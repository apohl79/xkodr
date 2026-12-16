"""ACP v1 agent over stdio that drives a shared Xkodr app-server."""

from __future__ import annotations

import json
import os
import queue
import sys
import threading
import time
from typing import Any, TextIO

from scripts.session_script_sdk import RpcError

from . import mapping
from .appserver import AppServerClient
from .session import AcpError
from .session import Options
from .session import PendingApproval
from .session import Run
from .session import Session
from .session import authority_meta
from .session import native_thread_meta
from .session import thread_params
from .session import confirm_mcp_live
from .session import verify_response

PROTOCOL_VERSION = 1
CANCEL_GRACE_SECONDS = 30.0
MCP_LIVE_SECONDS = 15.0


class Agent:
    def __init__(
        self,
        app: AppServerClient,
        options: Options,
        version: str,
        stdin: TextIO,
        stdout: TextIO,
    ) -> None:
        self.app = app
        self.options = options
        self.version = version
        self.stdin = stdin
        self.stdout = stdout
        self.sessions: dict[str, Session] = {}
        self.plan_supported = False
        self._out_lock = threading.Lock()
        self._client_ids = 0
        self._client_waiters: dict[int, tuple[threading.Event, list[Any]]] = {}
        app.on_notification = self._on_notification
        app.on_server_request = lambda m: threading.Thread(
            target=self._on_server_request, args=(m,), daemon=True
        ).start()

    # ---- stdio plumbing -------------------------------------------------
    def serve(self) -> None:
        for line in self.stdin:
            line = line.strip()
            if not line:
                continue
            try:
                message = json.loads(line)
            except json.JSONDecodeError:
                self._send({"jsonrpc": "2.0", "id": None,
                            "error": {"code": -32700, "message": "parse error"}})
                continue
            if "method" in message:
                self._note_ordering(message)
                threading.Thread(target=self._dispatch, args=(message,), daemon=True).start()
            else:
                self._client_response(message)
        for session in list(self.sessions.values()):
            if session.run:
                self.session_cancel({"sessionId": session.id})
        self.app.close()

    def _note_ordering(self, message: dict[str, Any]) -> None:
        """Track prompts and cancels in arrival order, before handler threads race."""
        params = message.get("params") or {}
        session = self.sessions.get(params.get("sessionId"))
        if session is None:
            return
        if message["method"] == "session/prompt" and message.get("id") is not None:
            with session.lock:
                session.pending_prompts += 1
        elif message["method"] == "session/cancel" and session.pending_prompts:
            session.cancel_early = True

    def _send(self, message: dict[str, Any]) -> None:
        text = json.dumps({"jsonrpc": "2.0", **message}, separators=(",", ":"))
        with self._out_lock:
            self.stdout.write(text + "\n")
            self.stdout.flush()

    def _notify_update(self, session_id: str, update: dict[str, Any]) -> None:
        self._send({"method": "session/update",
                    "params": {"sessionId": session_id, "update": update}})

    def _client_request(self, method: str, params: dict[str, Any], abort: threading.Event) -> Any:
        with self._out_lock:
            self._client_ids += 1
            request_id = self._client_ids
        done: tuple[threading.Event, list[Any]] = (threading.Event(), [])
        self._client_waiters[request_id] = done
        self._send({"id": request_id, "method": method, "params": params})
        while not done[0].wait(0.25):
            if abort.is_set() or self.app.closed:
                self._client_waiters.pop(request_id, None)
                return None
        return done[1][0] if done[1] else None

    def _client_response(self, message: dict[str, Any]) -> None:
        waiter = self._client_waiters.pop(message.get("id"), None)
        if waiter is not None:
            waiter[1].append(message.get("result") if "error" not in message else None)
            waiter[0].set()

    def _dispatch(self, message: dict[str, Any]) -> None:
        method, params, request_id = message["method"], message.get("params") or {}, message.get("id")
        handler = {
            "initialize": self.initialize,
            "session/new": self.session_new,
            "session/load": self.session_load,
            "session/prompt": self.session_prompt,
            "session/set_config_option": self.set_config_option,
            "session/cancel": self.session_cancel,
        }.get(method)
        if request_id is None:
            if handler:
                try:
                    handler(params)
                except Exception as error:  # notifications have no reply channel
                    print(f"xkodr-acp: {method} failed: {error}", file=sys.stderr)
            return
        try:
            if handler is None:
                raise AcpError(-32601, f"method not found: {method}")
            self._send({"id": request_id, "result": handler(params)})
        except AcpError as error:
            self._send({"id": request_id, "error": {"code": error.code, "message": error.message}})
        except (RpcError, KeyError, TypeError, mapping.MappingError) as error:
            self._send({"id": request_id, "error": {"code": -32000, "message": str(error)}})
        except Exception as error:
            print(f"xkodr-acp: {method} crashed: {error!r}", file=sys.stderr)
            self._send({"id": request_id, "error": {"code": -32603, "message": "internal error"}})

    # ---- ACP methods ----------------------------------------------------
    def initialize(self, params: dict[str, Any]) -> dict[str, Any]:
        client_plan = (params.get("clientCapabilities") or {}).get("plan")
        self.plan_supported = isinstance(client_plan, dict)
        identity = {
            "version": 2,
            "sessionIdEqualsNativeThreadId": True,
            "transport": "shared-app-server",
            "appServerEndpoint": self.app.endpoint,
            "appServer": self.app.server_info,
            "adapter": {"executablePath": os.path.realpath(sys.argv[0]),
                        "processId": os.getpid(), "version": self.version},
            "requestedRoute": {"model": self.options.model, "provider": self.options.provider},
            "attested": False,
        }
        return {
            "protocolVersion": min(PROTOCOL_VERSION, int(params.get("protocolVersion", 1))),
            "agentCapabilities": {
                "loadSession": True,
                "mcpCapabilities": {"http": True, "sse": False},
                "promptCapabilities": {"image": False, "audio": False, "embeddedContext": False},
                "_meta": {"xkodr/sessionIdentity": identity},
            },
            "agentInfo": {"name": "xkodr", "title": "Xkodr", "version": self.version},
            "authMethods": [],
        }

    def session_new(self, params: dict[str, Any]) -> dict[str, Any]:
        cwd = self._cwd(params)
        mcp = mapping.mcp_servers_to_config(params.get("mcpServers", []))
        request = thread_params(self.options, cwd, mcp)
        if self.options.model:
            request.update(model=self.options.model, modelWasExplicitlySelected=True)
        if self.options.provider:
            request["modelProvider"] = self.options.provider
        if self.options.model and self.options.provider:
            request["requireModelProvider"] = True
        response = self.app.request("thread/start", request)
        session = Session(response["thread"]["id"], cwd, mcp, response["model"], response["modelProvider"])
        try:
            if self.options.model not in (None, session.model) or self.options.provider not in (None, session.provider):
                raise AcpError(-32000, "Xkodr did not select the requested model and provider")
            verify_response(self.app, self.options, session, response)
        except (AcpError, RpcError):
            self._discard_thread(session.id)
            raise
        self.sessions[session.id] = session
        return {
            "sessionId": session.id,
            "configOptions": self._config_options(session),
            "_meta": self._meta(response),
        }

    def session_load(self, params: dict[str, Any]) -> dict[str, Any]:
        cwd = self._cwd(params)
        mcp = mapping.mcp_servers_to_config(params.get("mcpServers", []))
        session_id = params["sessionId"]
        existing = self.sessions.get(session_id)
        if existing and existing.run:
            raise AcpError(-32000, "session has a prompt in progress")
        if self.options.config and session_id in self.app.request("thread/loaded/list", {}).get("data", []):
            raise AcpError(-32000, "-c overrides cannot be applied to a thread that is already "
                                   "loaded in the shared app-server")
        request = {"threadId": session_id, **thread_params(self.options, cwd, mcp)}
        if self.options.model:
            request["model"] = self.options.model
        if self.options.provider:
            request["modelProvider"] = self.options.provider
        if self.options.model and self.options.provider:
            request["requireModelProvider"] = True
        try:
            response = self.app.request("thread/resume", request)
        except RpcError as error:
            if "active turn" not in str(error):
                raise
            # A native turn is running: attach read-only for history without
            # changing the route; prompts re-pin and are refused until it ends.
            for key in ("model", "modelProvider", "requireModelProvider"):
                request.pop(key, None)
            response = self.app.request("thread/resume", request)
        if response["thread"]["id"] != session_id:
            raise AcpError(-32000, "Xkodr resumed a different thread than requested")
        session = Session(session_id, cwd, mcp, response["model"], response["modelProvider"])
        if self.options.model not in (None, session.model) or self.options.provider not in (None, session.provider):
            raise AcpError(-32000, "Xkodr did not apply the requested model and provider")
        verify_response(self.app, self.options, session, response)
        self.sessions[session_id] = session
        for turn in response["thread"].get("turns", []):
            for item in turn.get("items", []):
                for update in mapping.replay_updates(item):
                    self._notify_update(session_id, update)
        return {"configOptions": self._config_options(session), "_meta": self._meta(response)}

    def set_config_option(self, params: dict[str, Any]) -> dict[str, Any]:
        session = self._session(params)
        with session.lock:
            if session.run:
                raise AcpError(-32000, "cannot change the route while a prompt is running")
            value, option = params["value"], params["configId"]
            allowed = {o["id"]: {c["value"] for c in o["options"]} for o in self._config_options(session)}
            if option not in allowed or value not in allowed[option]:
                raise AcpError(-32602, "unknown configuration option or value")
            model = value if option == "model" else session.model
            provider = value if option == "provider" else session.provider
            response = self.app.request("thread/resume", {
                "threadId": session.id, **thread_params(self.options, session.cwd, session.mcp),
                "model": model, "modelProvider": provider, "requireModelProvider": True,
            })
            candidate = Session(session.id, session.cwd, session.mcp, model, provider)
            verify_response(self.app, self.options, candidate, response)
            session.model, session.provider = model, provider
        return {"configOptions": self._config_options(session)}

    def session_cancel(self, params: dict[str, Any]) -> None:
        session = self.sessions.get(params.get("sessionId"))
        run = session.run if session else None
        if run is None:
            return
        run.cancel.set()
        for approval in list(run.pending):
            approval.cancelled.set()
        self._interrupt(session, run)

    def session_prompt(self, params: dict[str, Any]) -> dict[str, Any]:
        session = self._session(params)
        try:
            items = mapping.prompt_to_input(params["prompt"])
            with session.lock:
                if session.run:
                    raise AcpError(-32000, "session already has a prompt in progress")
                run = session.run = Run()
                if session.cancel_early:
                    run.cancel.set()
                    session.cancel_early = False
        finally:
            with session.lock:
                session.pending_prompts -= 1
                if not session.pending_prompts:
                    session.cancel_early = False
        try:
            return self._run_prompt(session, run, items)
        finally:
            with session.lock:
                session.run = None

    # ---- turn execution -------------------------------------------------
    def _run_prompt(self, session: Session, run: Run, items: list[dict[str, Any]]) -> dict[str, Any]:
        resume_request = {
            "threadId": session.id,
            **thread_params(self.options, session.cwd, session.mcp),
            "model": session.model, "modelProvider": session.provider,
            "requireModelProvider": True,
        }
        for attempt in range(6):  # the previous turn may still be winding down
            try:
                resume = self.app.request("thread/resume", resume_request)
                break
            except RpcError as error:
                if "active turn" not in str(error):
                    raise
                if attempt == 5:
                    raise AcpError(-32000, "the Xkodr thread has an active turn; "
                                           "wait for it to finish before prompting") from error
                time.sleep(0.5)
        verify_response(self.app, self.options, session, resume)
        thread = resume["thread"]
        if thread.get("status", {}).get("type") == "active" or any(
            turn.get("status") == "inProgress" for turn in thread.get("turns", [])
        ):
            raise AcpError(-32000, "the Xkodr thread has an active turn started elsewhere; "
                                   "wait for it to finish before prompting")
        self._notify_update(session.id, {
            "sessionUpdate": "config_option_update", "configOptions": self._config_options(session)})
        if run.cancel.is_set():
            return {"stopReason": "cancelled"}
        turn_request: dict[str, Any] = {
            "threadId": session.id, "input": items, "cwd": session.cwd,
            "model": session.model, "modelProvider": session.provider,
            "requireModelProvider": True, "exclusive": True,
        }
        if self.options.approval_policy:
            turn_request["approvalPolicy"] = self.options.approval_policy
        if self.options.sandbox:
            turn_request["sandboxPolicy"] = resume["sandbox"]
        try:
            run.turn_id = self.app.request("turn/start", turn_request)["turn"]["id"]
        except RpcError as error:
            raise AcpError(-32000, f"the Xkodr thread refused the turn: {error}") from error
        if run.cancel.is_set():
            self._interrupt(session, run)
        if session.mcp:
            try:
                confirm_mcp_live(self.app, session, MCP_LIVE_SECONDS, run.cancel)
            except AcpError:
                self._interrupt(session, run)
                raise
        usage: dict[str, Any] | None = None
        failure: str | None = None
        failed_at = 0.0
        cancelled_at: float | None = None
        while True:
            if self.app.closed:
                raise AcpError(-32000, "the shared app-server connection closed during the prompt")
            if run.cancel.is_set():
                cancelled_at = cancelled_at or _now()
                if _now() - cancelled_at > CANCEL_GRACE_SECONDS:
                    return {"stopReason": "cancelled"}
            if failure and _now() - failed_at > 10.0:
                raise AcpError(-32000, failure)  # rejected turns emit no completion
            try:
                event = run.events.get(timeout=0.25)
            except queue.Empty:
                continue
            method, body = event["method"], event.get("params", {})
            turn_id = body.get("turnId") or (body.get("turn") or {}).get("id")
            if turn_id != run.turn_id:
                continue
            if method == "error" and not body.get("willRetry"):
                # Keep draining until turn/completed so late approvals are answered.
                failure, failed_at = body["error"]["message"], _now()
                continue
            if method == "turn/completed":
                if run.cancel.is_set() and body["turn"].get("status") != "completed":
                    return {"stopReason": "cancelled"}
                if failure and body["turn"].get("status") == "failed":
                    raise AcpError(-32000, failure)
                return self._finish(body["turn"], usage)
            if method == "thread/tokenUsage/updated":
                usage = body["tokenUsage"]
            update = mapping.notification_update(method, body, plan_supported=self.plan_supported)
            if update:
                self._notify_update(session.id, update)

    def _finish(self, turn: dict[str, Any], usage: dict[str, Any] | None) -> dict[str, Any]:
        meta = {"xkodr/tokenUsage": usage} if usage else None
        status = turn.get("status")
        if status == "completed":
            result: dict[str, Any] = {"stopReason": "end_turn"}
        elif status == "interrupted":
            result = {"stopReason": "cancelled"}
        else:
            raise AcpError(-32000, (turn.get("error") or {}).get("message", "Xkodr turn failed"))
        if meta:
            result["_meta"] = meta
        return result

    def _interrupt(self, session: Session, run: Run) -> None:
        if run.turn_id:
            try:
                self.app.request("turn/interrupt", {"threadId": session.id, "turnId": run.turn_id})
            except RpcError as error:
                print(f"xkodr-acp: turn/interrupt failed: {error}", file=sys.stderr)

    # ---- app-server events ----------------------------------------------
    def _on_notification(self, message: dict[str, Any]) -> None:
        session = self.sessions.get((message.get("params") or {}).get("threadId"))
        run = session.run if session else None
        if run is not None:
            run.events.put(message)

    def _on_server_request(self, message: dict[str, Any]) -> None:
        method, params, request_id = message["method"], message.get("params") or {}, message["id"]
        session = self.sessions.get(params.get("threadId"))
        run = session.run if session else None
        tool_call = mapping.approval_request(method, params)
        if run is None:
            return  # another controller owns this thread's approvals
        if tool_call is None:
            self.app.respond_error(request_id, -32601, f"xkodr-acp does not handle {method}")
            return
        pending = PendingApproval()
        run.pending.add(pending)
        try:
            response = self._client_request("session/request_permission", {
                "sessionId": session.id, "toolCall": tool_call,
                "options": mapping.PERMISSION_OPTIONS}, pending.cancelled)
        finally:
            run.pending.discard(pending)
        outcome = None if pending.cancelled.is_set() or not response else response.get("outcome")
        self.app.respond(request_id, mapping.approval_response(method, outcome))

    def _discard_thread(self, thread_id: str) -> None:
        """Remove a thread this adapter created but could not hand to the client."""
        try:
            self.app.request("thread/delete", {"threadId": thread_id})
        except RpcError as error:
            print(f"xkodr-acp: could not discard thread {thread_id}: {error}", file=sys.stderr)

    # ---- helpers --------------------------------------------------------
    def _session(self, params: dict[str, Any]) -> Session:
        session = self.sessions.get(params.get("sessionId"))
        if session is None:
            raise AcpError(-32602, f"unknown session {params.get('sessionId')!r}")
        return session

    @staticmethod
    def _cwd(params: dict[str, Any]) -> str:
        cwd = params.get("cwd")
        if not isinstance(cwd, str) or not os.path.isabs(cwd):
            raise AcpError(-32602, "session cwd must be an absolute path")
        return cwd

    def _meta(self, response: dict[str, Any]) -> dict[str, Any]:
        return {
            "xkodr/nativeThread": native_thread_meta(response["thread"]),
            "xkodr/authority": authority_meta(self.options, response),
        }

    def _config_options(self, session: Session) -> list[dict[str, Any]]:
        models = {session.model}
        providers = {session.provider}
        try:
            for model in self.app.request("model/list", {}).get("data", []):
                models.add(model["model"])
                if model.get("providerId"):
                    providers.add(model["providerId"])
        except RpcError:
            pass

        def select(option_id: str, name: str, current: str, values: set[str], category: str) -> dict[str, Any]:
            return {"id": option_id, "name": name, "type": "select", "category": category,
                    "currentValue": current,
                    "options": [{"value": v, "name": v} for v in sorted(values)]}

        return [select("model", "Model", session.model, models, "model"),
                select("provider", "Provider", session.provider, providers, "_provider")]


def _now() -> float:
    return time.monotonic()
