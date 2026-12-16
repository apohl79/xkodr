"""Thread-safe JSON-RPC client for the shared Xkodr app-server."""

from __future__ import annotations

from collections.abc import Callable
import itertools
import os
from pathlib import Path
import threading
from typing import Any

from scripts.session_script_sdk import RpcError
from scripts.session_script_sdk import WebSocketTransport

CONNECT_TIMEOUT_SECONDS = 10.0


def default_socket_path() -> Path:
    home = os.environ.get("XKODR_HOME") or str(Path.home() / ".xkodr")
    return Path(home) / "app-server-control" / "app-server-control.sock"


class AppServerClient:
    """One connection to the shared app-server with a background reader."""

    def __init__(self, transport: WebSocketTransport) -> None:
        self._transport = transport
        self._write_lock = threading.Lock()
        raw_send = transport._send

        def locked_send(opcode: int, payload: bytes) -> None:
            # The reader thread answers pings through the same transport.
            with self._write_lock:
                raw_send(opcode, payload)

        transport._send = locked_send  # type: ignore[method-assign]
        self._ids = itertools.count(1)
        self._pending: dict[int, "_Waiter"] = {}
        self._pending_lock = threading.Lock()
        self._closed = threading.Event()
        self.on_notification: Callable[[dict[str, Any]], None] = lambda _message: None
        self.on_server_request: Callable[[dict[str, Any]], None] = lambda _message: None
        self.on_closed: Callable[[], None] = lambda: None
        self.server_info: dict[str, Any] = {}
        self.endpoint = ""

    @classmethod
    def connect(
        cls, *, socket_path: Path | None, url: str | None, client_version: str
    ) -> "AppServerClient":
        try:
            if url:
                transport = WebSocketTransport(url, CONNECT_TIMEOUT_SECONDS)
            else:
                path = socket_path or default_socket_path()
                transport = WebSocketTransport.connect_unix_socket(
                    path, CONNECT_TIMEOUT_SECONDS
                )
        except (OSError, RpcError) as error:
            target = url or str(socket_path or default_socket_path())
            raise RpcError(
                f"no shared Xkodr app-server is reachable at {target}: {error}"
            ) from error
        transport.socket.settimeout(None)
        client = cls(transport)
        client.endpoint = url or str(socket_path or default_socket_path())
        transport.send_json(
            {
                "id": 0,
                "method": "initialize",
                "params": {
                    "clientInfo": {
                        "name": "xkodr-acp",
                        "title": "Xkodr ACP adapter",
                        "version": client_version,
                    },
                    "capabilities": {"experimentalApi": True},
                },
            }
        )
        response = transport.receive_json()
        if response.get("id") != 0 or "error" in response:
            raise RpcError(f"app-server initialize failed: {response.get('error')}")
        client.server_info = response.get("result", {})
        transport.send_json({"method": "initialized"})
        threading.Thread(target=client._read_loop, name="app-server", daemon=True).start()
        return client

    def request(
        self, method: str, params: dict[str, Any], *, timeout: float | None = None
    ) -> dict[str, Any]:
        request_id = next(self._ids)
        waiter = _Waiter()
        with self._pending_lock:
            if self._closed.is_set():
                raise RpcError("app-server connection is closed")
            self._pending[request_id] = waiter
        self._send({"id": request_id, "method": method, "params": params})
        if not waiter.event.wait(timeout):
            with self._pending_lock:
                pending = self._pending.pop(request_id, None)
            if pending is not None:
                raise RpcError(f"app-server request {method} timed out")
        message = waiter.message
        if message is None:
            raise RpcError("app-server connection closed")
        error = message.get("error")
        if isinstance(error, dict):
            raise RpcError(str(error.get("message", "request failed")), error.get("code"))
        result = message.get("result", {})
        return result if isinstance(result, dict) else {}

    def respond(self, request_id: Any, result: dict[str, Any]) -> None:
        self._send({"id": request_id, "result": result})

    def respond_error(self, request_id: Any, code: int, message: str) -> None:
        self._send({"id": request_id, "error": {"code": code, "message": message}})

    @property
    def closed(self) -> bool:
        return self._closed.is_set()

    def close(self) -> None:
        self._closed.set()
        self._transport.close()

    def _send(self, message: dict[str, Any]) -> None:
        self._transport.send_json(message)

    def _read_loop(self) -> None:
        try:
            while True:
                message = self._transport.receive_json()
                if message.get("method") is None:
                    self._resolve(message)
                elif message.get("id") is None:
                    self.on_notification(message)
                else:
                    self.on_server_request(message)
        except (OSError, RpcError):
            pass
        finally:
            self._closed.set()
            with self._pending_lock:
                waiters = list(self._pending.values())
                self._pending.clear()
                for waiter in waiters:
                    waiter.event.set()
            self.on_closed()

    def _resolve(self, message: dict[str, Any]) -> None:
        with self._pending_lock:
            waiter = self._pending.pop(message.get("id"), None)
            if waiter is not None:
                waiter.message = message
                waiter.event.set()


class _Waiter:
    def __init__(self) -> None:
        self.event = threading.Event()
        self.message: dict[str, Any] | None = None
