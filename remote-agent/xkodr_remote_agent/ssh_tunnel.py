"""Manage SSH local forwards in a persistent background event loop."""

import asyncio
import hashlib
from concurrent.futures import CancelledError as FutureCancelledError
from concurrent.futures import TimeoutError as FutureTimeoutError
import ipaddress
from pathlib import Path
import re
import shlex
import threading

import asyncssh

from .errors import BrokerError


_DESTINATION = re.compile(r"(?P<user>[A-Za-z0-9._-]{1,128})@(?P<host>[^@\s]{1,253})\Z")
_MAX_ALGORITHMS = 16
_MAX_PATH_LENGTH = 4096
_MAX_KEEPALIVE_INTERVAL = 300
_MAX_KEEPALIVE_COUNT = 20
_MAX_OPEN_SECONDS = 30


def _integer(value, minimum, maximum, default):
    if value is None:
        return default
    if (
        not isinstance(value, int)
        or isinstance(value, bool)
        or not minimum <= value <= maximum
    ):
        raise ValueError("Invalid SSH tunnel numeric setting")
    return value


def _absolute_file(value, *, must_exist):
    if value is None:
        return None
    if not isinstance(value, str) or not 1 <= len(value) <= _MAX_PATH_LENGTH:
        raise ValueError("Invalid SSH tunnel file path")
    path = Path(value).expanduser()
    if not path.is_absolute():
        raise ValueError("SSH tunnel file paths must be absolute")
    if must_exist and not path.is_file():
        raise ValueError("SSH tunnel file must exist and be a regular file")
    return str(path)


def _host(value, *, allow_ip):
    if not isinstance(value, str) or not 1 <= len(value) <= 253:
        raise ValueError("Invalid SSH tunnel host")
    if any(character.isspace() or ord(character) < 33 for character in value):
        raise ValueError("Invalid SSH tunnel host")
    candidate = value[1:-1] if value.startswith("[") and value.endswith("]") else value
    try:
        parsed = ipaddress.ip_address(candidate)
    except ValueError:
        if (
            not allow_ip
            or len(value) > 253
            or not re.fullmatch(r"[A-Za-z0-9.-]+", value)
            or any(not label or len(label) > 63 for label in value.rstrip(".").split("."))
        ):
            raise ValueError("Invalid SSH tunnel host")
        return value
    if parsed.version == 6 and candidate != value and not (value.startswith("[") and value.endswith("]")):
        raise ValueError("Invalid SSH tunnel host")
    return str(parsed)


def _normalize_config(config, *, check_files=True):
    if not isinstance(config, dict):
        raise ValueError("SSH tunnel config must be an object")
    allowed = {
        "destination",
        "port",
        "forwardHost",
        "forwardPort",
        "identityFile",
        "knownHostsFile",
        "hostKey",
        "agentPath",
        "identitiesOnly",
        "serverHostKeyAlgorithms",
        "keepaliveInterval",
        "keepaliveCountMax",
    }
    if set(config) - allowed:
        raise ValueError("SSH tunnel config contains unsupported fields")

    destination = config.get("destination")
    match = _DESTINATION.fullmatch(destination) if isinstance(destination, str) else None
    if match is None:
        raise ValueError("SSH tunnel destination must be explicit user@host")
    if "forwardPort" not in config:
        raise ValueError("SSH tunnel forwardPort is required")
    host = _host(match["host"], allow_ip=True)
    forward_host = _host(config.get("forwardHost", "127.0.0.1"), allow_ip=True)

    algorithms = config.get("serverHostKeyAlgorithms")
    if algorithms is not None:
        if isinstance(algorithms, str):
            algorithms = algorithms.split(",")
        if (
            not isinstance(algorithms, (list, tuple))
            or not 1 <= len(algorithms) <= _MAX_ALGORITHMS
            or any(
                not isinstance(item, str)
                or not 1 <= len(item) <= 128
                or not re.fullmatch(r"[A-Za-z0-9@._+-]+", item)
                for item in algorithms
            )
        ):
            raise ValueError("Invalid SSH server host key algorithms")
        algorithms = tuple(algorithms)
    identities_only = config.get("identitiesOnly", True)
    if not isinstance(identities_only, bool):
        raise ValueError("Invalid SSH identitiesOnly setting")
    host_key = config.get("hostKey")
    if host_key is not None and (
        not isinstance(host_key, str)
        or not re.fullmatch(r"[A-Za-z0-9@._+-]{1,128} [A-Za-z0-9+/=]{1,8192}", host_key)
    ):
        raise ValueError("Invalid SSH server host key")
    agent_path = config.get("agentPath")
    if agent_path is not None:
        if not isinstance(agent_path, str) or not 1 <= len(agent_path) <= _MAX_PATH_LENGTH:
            raise ValueError("Invalid SSH agent socket path")
        agent_path = str(Path(agent_path).expanduser())
        if not Path(agent_path).is_absolute():
            raise ValueError("SSH agent socket path must be absolute")

    return {
        "destination": f"{match['user']}@{host}",
        "host": host,
        "username": match["user"],
        "port": _integer(config.get("port"), 1, 65535, 22),
        "forwardHost": forward_host,
        "forwardPort": _integer(config.get("forwardPort"), 1, 65535, None),
        "identityFile": _absolute_file(config.get("identityFile"), must_exist=check_files),
        "knownHostsFile": _absolute_file(config.get("knownHostsFile"), must_exist=check_files),
        "hostKey": host_key,
        "agentPath": agent_path,
        "identitiesOnly": identities_only and agent_path is None,
        "serverHostKeyAlgorithms": algorithms,
        "keepaliveInterval": _integer(
            config.get("keepaliveInterval"), 1, _MAX_KEEPALIVE_INTERVAL, 30
        ),
        "keepaliveCountMax": _integer(
            config.get("keepaliveCountMax"), 1, _MAX_KEEPALIVE_COUNT, 3
        ),
    }


def _config_key(config):
    return tuple(
        config[key]
        for key in (
            "destination",
            "port",
            "forwardHost",
            "forwardPort",
            "identityFile",
            "knownHostsFile",
            "hostKey",
            "agentPath",
            "identitiesOnly",
            "serverHostKeyAlgorithms",
            "keepaliveInterval",
            "keepaliveCountMax",
        )
    )


def _pinned_host_key(config):
    host = config["host"]
    name = f"[{host}]:{config['port']}" if config["port"] != 22 else host
    return asyncssh.import_known_hosts(f"{name} {config['hostKey']}\n")


def provision_key(config, password, directory):
    """Install a new passwordless tunnel key using a one-time SSH password.

    The invitation's pinned host key is required, so the password is never sent to
    an unverified server. The key may only open the invited forward.
    """
    normalized = _normalize_config(config, check_files=False)
    if normalized["hostKey"] is None:
        raise ValueError("This invitation does not carry the SSH server host key")
    if not isinstance(password, str) or not 1 <= len(password) <= 1024:
        raise ValueError("Invalid SSH password")
    name = hashlib.sha256(
        f"{normalized['destination']}:{normalized['port']}".encode()
    ).hexdigest()[:16]
    folder = Path(directory) / name
    key_path = folder / "id_ed25519"
    if key_path.is_file():
        key = asyncssh.read_private_key(str(key_path))
    else:
        key = asyncssh.generate_private_key("ssh-ed25519", comment="xkodr-tunnel")
    forward = normalized["forwardHost"]
    forward = f"[{forward}]" if ":" in forward else forward
    public = key.export_public_key().decode().strip().split(" ")
    line = (
        f'restrict,port-forwarding,permitopen="{forward}:{normalized["forwardPort"]}" '
        f"{public[0]} {public[1]} xkodr-tunnel"
    )
    quoted = shlex.quote(line)
    command = (
        "umask 077 && mkdir -p ~/.ssh && touch ~/.ssh/authorized_keys && "
        f"(grep -qxF {quoted} ~/.ssh/authorized_keys || "
        f"printf '%s\\n' {quoted} >> ~/.ssh/authorized_keys)"
    )

    async def install():
        async with asyncssh.connect(
            normalized["host"],
            config=[],
            port=normalized["port"],
            username=normalized["username"],
            password=password,
            client_keys=None,
            agent_path=None,
            known_hosts=_pinned_host_key(normalized),
            preferred_auth="password,keyboard-interactive",
            login_timeout=15,
        ) as connection:
            await connection.run(command, check=True, timeout=20)

    asyncio.run(install())
    folder.mkdir(mode=0o700, parents=True, exist_ok=True)
    key_path.touch(mode=0o600)
    key_path.write_bytes(key.export_private_key())
    return {
        **{k: v for k, v in config.items() if k not in ("knownHostsFile", "agentPath")},
        "identityFile": str(key_path),
        "identitiesOnly": True,
    }


class SshTunnelManager:
    """Keep local SSH forwards alive across synchronous callers."""

    def __init__(self):
        self._lock = threading.RLock()
        self._loop = None
        self._thread = None
        self._opening = {}
        self._tunnels = {}

    def open(self, config):
        """Open or reuse a loopback-only forward and return its local port."""
        normalized = _normalize_config(config)
        key = _config_key(normalized)
        with self._lock:
            loop = self._ensure_loop()
            future = self._submit(loop, self._open(key, normalized))
        try:
            return future.result(timeout=_MAX_OPEN_SECONDS)
        except FutureTimeoutError:
            future.cancel()
            raise
        except FutureCancelledError as error:
            raise BrokerError.unavailable("SSH tunnel connection was cancelled") from error

    def close(self, config):
        """Close the forward identified by ``config`` if it is open."""
        normalized = _normalize_config(config, check_files=False)
        key = _config_key(normalized)
        with self._lock:
            if self._loop is None:
                return
            self._submit(self._loop, self._close(key)).result(timeout=_MAX_OPEN_SECONDS)

    def close_all(self):
        """Close every active forward and stop the manager's event loop."""
        with self._lock:
            loop = self._loop
            thread = self._thread
            if loop is None:
                return
            self._submit(loop, self._close_all()).result(timeout=_MAX_OPEN_SECONDS)
            loop.call_soon_threadsafe(loop.stop)
            if thread is not None and thread is not threading.current_thread():
                thread.join(timeout=_MAX_OPEN_SECONDS)
            self._loop = None
            self._thread = None

    def _ensure_loop(self):
        if self._loop is not None and self._thread is not None and self._thread.is_alive():
            return self._loop

        ready = threading.Event()
        loop = asyncio.new_event_loop()

        def run():
            asyncio.set_event_loop(loop)
            ready.set()
            loop.run_forever()
            loop.run_until_complete(loop.shutdown_asyncgens())
            loop.close()

        thread = threading.Thread(target=run, name="xkodr-ssh-tunnels", daemon=True)
        thread.start()
        if not ready.wait(timeout=_MAX_OPEN_SECONDS):
            raise RuntimeError("SSH tunnel event loop failed to start")
        self._loop = loop
        self._thread = thread
        return loop

    @staticmethod
    def _submit(loop, coroutine):
        try:
            running_loop = asyncio.get_running_loop()
        except RuntimeError:
            running_loop = None
        if running_loop is loop:
            coroutine.close()
            raise RuntimeError("SshTunnelManager.open/close cannot run on its own event loop")
        return asyncio.run_coroutine_threadsafe(coroutine, loop)

    async def _open(self, key, config):
        if key in self._opening:
            raise BrokerError.unavailable("SSH tunnel connection is already in progress")
        existing = self._tunnels.get(key)
        if existing is not None and not existing["connection"].is_closed():
            return existing["localPort"]
        self._opening[key] = asyncio.current_task()
        try:
            return await self._connect(key, config)
        finally:
            self._opening.pop(key)

    async def _connect(self, key, config):
        existing = self._tunnels.get(key)
        if existing is not None:
            await self._close_tunnel(key)

        connection_config = {
            "config": [],
            "port": config["port"],
            "username": config["username"],
            "keepalive_interval": config["keepaliveInterval"],
            "keepalive_count_max": config["keepaliveCountMax"],
            "login_timeout": 15,
        }
        if config["identityFile"] is not None:
            connection_config["client_keys"] = [config["identityFile"]]
        if config["agentPath"] is not None:
            connection_config["agent_path"] = config["agentPath"]
        elif config["identitiesOnly"]:
            connection_config["agent_path"] = None
        if config["serverHostKeyAlgorithms"] is not None:
            connection_config["server_host_key_algs"] = config[
                "serverHostKeyAlgorithms"
            ]
        if config["hostKey"] is not None:
            connection_config["known_hosts"] = _pinned_host_key(config)
        elif config["knownHostsFile"] is not None:
            connection_config["known_hosts"] = config["knownHostsFile"]
        connection = await asyncssh.connect(config["host"], **connection_config)
        try:
            listener = await connection.forward_local_port(
                "127.0.0.1",
                0,
                config["forwardHost"],
                config["forwardPort"],
            )
        except BaseException:
            connection.close()
            await connection.wait_closed()
            raise
        local_port = listener.get_port()
        self._tunnels[key] = {
            "connection": connection,
            "listener": listener,
            "localPort": local_port,
        }
        return local_port

    async def _close(self, key):
        opening = self._opening.get(key)
        if opening is not None:
            opening.cancel()
            await asyncio.gather(opening, return_exceptions=True)
        await self._close_tunnel(key)

    async def _close_tunnel(self, key):
        tunnel = self._tunnels.pop(key, None)
        if tunnel is None:
            return
        tunnel["listener"].close()
        tunnel["connection"].close()
        await tunnel["connection"].wait_closed()

    async def _close_all(self):
        for key in self._opening.keys() | self._tunnels.keys():
            await self._close(key)


ssh_tunnel_manager = SshTunnelManager()
