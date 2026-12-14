"""Crash-safe installation of issuer-managed bridge transport credentials."""

import hashlib
import json
import os
from pathlib import Path
import stat
import tempfile

from .host_gui_config import _write_file

NAMES = ("bridge-ca.crt", "host.crt", "host.key")


def _fingerprint(value):
    return None if value is None else hashlib.sha256(value).hexdigest()


def _sync_directory(directory):
    if os.name == "nt":
        import ctypes

        kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
        kernel32.CreateFileW.argtypes = [
            ctypes.c_wchar_p,
            ctypes.c_uint32,
            ctypes.c_uint32,
            ctypes.c_void_p,
            ctypes.c_uint32,
            ctypes.c_uint32,
            ctypes.c_void_p,
        ]
        kernel32.CreateFileW.restype = ctypes.c_void_p
        kernel32.FlushFileBuffers.argtypes = [ctypes.c_void_p]
        kernel32.FlushFileBuffers.restype = ctypes.c_int
        kernel32.CloseHandle.argtypes = [ctypes.c_void_p]
        kernel32.CloseHandle.restype = ctypes.c_int
        handle = kernel32.CreateFileW(
            str(directory),
            0x40000000,
            0x00000001 | 0x00000002 | 0x00000004,
            None,
            3,
            0x02000000,
            None,
        )
        if handle == ctypes.c_void_p(-1).value:
            raise ctypes.WinError(ctypes.get_last_error())
        try:
            if not kernel32.FlushFileBuffers(handle):
                raise ctypes.WinError(ctypes.get_last_error())
        finally:
            kernel32.CloseHandle(handle)
        return
    descriptor = os.open(directory, os.O_RDONLY | getattr(os, "O_DIRECTORY", 0))
    try:
        os.fsync(descriptor)
    finally:
        os.close(descriptor)


def install_managed(transport, old, credentials):
    pending = transport / "issuer-pending.json"
    record = {
        "old": [_fingerprint(value) for value in old],
        "new": [value.decode("ascii") for value in credentials],
    }
    data = json.dumps(record).encode()
    if len(data) > 200 * 1024:
        raise ValueError("Bridge credential transaction exceeds size limit")
    descriptor, temporary_name = tempfile.mkstemp(
        dir=transport, prefix=".issuer-pending."
    )
    temporary = Path(temporary_name)
    try:
        with os.fdopen(descriptor, "wb") as stream:
            stream.write(data)
            stream.flush()
            os.fsync(stream.fileno())
        try:
            os.link(temporary, pending)
        except FileExistsError as error:
            raise ValueError("An interrupted bridge enrollment must be recovered first") from error
    finally:
        temporary.unlink(missing_ok=True)
    _sync_directory(transport)
    recover_managed(transport)


def recover_managed(transport):
    for temporary in transport.glob(".issuer-pending.*"):
        info = temporary.lstat()
        if (
            stat.S_ISREG(info.st_mode) and info.st_uid == os.getuid()
            and not info.st_mode & 0o077
        ):
            temporary.unlink()
    pending = transport / "issuer-pending.json"
    try:
        descriptor = os.open(pending, os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0))
    except FileNotFoundError:
        return False
    with os.fdopen(descriptor, "rb") as stream:
        info = os.fstat(stream.fileno())
        if (
            not stat.S_ISREG(info.st_mode) or info.st_uid != os.getuid()
            or info.st_mode & 0o077 or info.st_size > 200 * 1024
        ):
            raise ValueError("Invalid pending bridge credential transaction")
        try:
            record = json.loads(stream.read(200 * 1024 + 1))
            if (
                set(record) != {"old", "new"}
                or not isinstance(record["old"], list) or len(record["old"]) != 3
                or not isinstance(record["new"], list) or len(record["new"]) != 3
                or any(not isinstance(value, str) for value in record["new"])
                or any(value is not None and (
                    not isinstance(value, str) or len(value) != 64
                ) for value in record["old"])
            ):
                raise ValueError("Invalid pending transaction")
            credentials = tuple(value.encode("ascii") for value in record["new"])
        except (ValueError, TypeError, UnicodeError) as error:
            raise ValueError("Invalid pending bridge credential transaction") from error
    from .host_bridge_connector import _credentials

    with tempfile.TemporaryDirectory(prefix="xkodr-bridge-recovery-") as directory:
        temporary = [Path(directory) / name for name in NAMES]
        for path, credential in zip(temporary, credentials):
            path.write_bytes(credential)
        _credentials(transport.parent.parent, *temporary)
    new = [_fingerprint(value) for value in credentials]
    for name, old, expected in zip(NAMES, record["old"], new):
        path = transport / name
        try:
            info = path.lstat()
        except FileNotFoundError:
            actual = None
        else:
            if not stat.S_ISREG(info.st_mode) or info.st_size > 64 * 1024:
                raise ValueError("Bridge credentials changed during enrollment; none were changed")
            actual = _fingerprint(path.read_bytes())
        if actual not in (old, expected):
            raise ValueError("Bridge credentials changed during enrollment; none were changed")
    _sync_directory(transport)
    _write_file(
        transport / "issuer-managed.json",
        json.dumps({"credentials": [new]}).encode(),
    )
    for name, credential in zip(NAMES, credentials):
        _write_file(transport / name, credential)
    _sync_directory(transport)
    pending.unlink()
    _sync_directory(transport)
    return True
