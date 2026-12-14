"""Enroll a host transport identity using the owner's verified SSH access."""

from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import stat
import subprocess
import tempfile
import threading
from types import SimpleNamespace
from urllib.parse import urlsplit

from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec
from cryptography.x509.oid import NameOID

from .bridge_settings import bridge_enabled, bridge_lock
from .host_bridge_connector import _credentials, setup_connector
from .host_bridge_setup import _addresses, _port_state, check_bridge_route
from .host_gui_bridge import load_bridge_config


def enroll_bridge(home, origin):
    if not isinstance(origin, str):
        raise ValueError("Expected a sendnix bridge origin")
    parsed = urlsplit(origin)
    if (
        parsed.hostname != "sendnix.de" or parsed.scheme != "https"
        or parsed.port not in range(50001, 50011)
        or origin != f"https://sendnix.de:{parsed.port}"
    ):
        raise ValueError("Expected a sendnix bridge port in 50001–50010")
    if not bridge_enabled(home):
        raise ValueError("Bridge access is disabled in this computer's Settings")
    existing = load_bridge_config(home)
    if existing is not None and existing.origin != origin:
        raise ValueError("This host already has a bridge origin; repair that route instead")
    state = _port_state(_addresses("sendnix.de"), parsed.port, home=home, host="sendnix.de")
    owned_route = existing is not None and check_bridge_route(
        SimpleNamespace(origin=existing.origin, tls_certificate=existing.tls_cert.read_bytes()),
        home=home,
    ) == "ready"
    if state != "unused" and not owned_route:
        raise ValueError("The bridge port is not confirmed unused; check the existing route")

    transport = Path(home) / "bridge" / "transport"
    if transport.is_dir():
        from .host_bridge_transaction import recover_managed

        with bridge_lock(home):
            recover_managed(transport)
    paths = [transport / name for name in ("bridge-ca.crt", "host.crt", "host.key")]
    present = [path.exists() or path.is_symlink() for path in paths]
    current = (None, None, None)
    key = None
    if any(present):
        if not all(present):
            raise ValueError("Existing bridge transport credentials are incomplete; none were changed")
        try:
            _credentials(home, None, None, None)
        except ValueError:
            marker = transport / "issuer-managed.json"
            try:
                info = marker.lstat()
                if (
                    not stat.S_ISREG(info.st_mode) or info.st_uid != os.getuid()
                    or info.st_mode & 0o077 or info.st_size > 4096
                ):
                    raise ValueError("Invalid issuer ownership record")
                record = json.loads(marker.read_bytes())
                if any(path.stat().st_size > 64 * 1024 for path in paths):
                    raise ValueError("Oversized transport credential")
                current = tuple(path.read_bytes() for path in paths)
                fingerprints = [hashlib.sha256(value).hexdigest() for value in current]
                if set(record) != {"credentials"} or fingerprints not in record["credentials"]:
                    raise ValueError("Credentials do not match issuer ownership record")
                _credentials(home, None, None, None, allow_expired_client=True)
                certificate = x509.load_pem_x509_certificate(current[1])
                if certificate.not_valid_after_utc > datetime.now(timezone.utc):
                    raise ValueError("Credentials have not expired")
                key = serialization.load_pem_private_key(current[2], password=None)
            except (OSError, ValueError, TypeError, KeyError) as error:
                raise ValueError(
                    "Existing bridge credentials cannot be renewed automatically; none were changed"
                ) from error
        else:
            return setup_connector(home, origin)

    if key is None:
        key = ec.generate_private_key(ec.SECP256R1())
    csr = (
        x509.CertificateSigningRequestBuilder()
        .subject_name(x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, "xkodr-host")]))
        .sign(key, hashes.SHA256())
        .public_bytes(serialization.Encoding.PEM)
    )
    try:
        process = subprocess.Popen(
            ["ssh", "-l", "xkodr-bridge-issuer", "-o", "BatchMode=yes", "-o", "StrictHostKeyChecking=yes",
             "-o", "ConnectTimeout=10", "sendnix.de", "/usr/local/libexec/xkodr-bridge-issuer"],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
        )
    except OSError as error:
        raise ValueError("Could not start SSH for bridge enrollment") from error
    output = {}

    def read_bounded(name, stream, limit):
        output[name] = stream.read(limit + 1)
        if len(output[name]) > limit:
            process.kill()

    readers = [
        threading.Thread(target=read_bounded, args=("stdout", process.stdout, 65536), daemon=True),
        threading.Thread(target=read_bounded, args=("stderr", process.stderr, 4096), daemon=True),
    ]
    for reader in readers:
        reader.start()
    try:
        process.stdin.write(csr)
        process.stdin.close()
        process.wait(timeout=30)
    except (OSError, subprocess.TimeoutExpired) as error:
        process.kill()
        process.wait()
        raise ValueError("SSH bridge enrollment failed or timed out") from error
    finally:
        for reader in readers:
            reader.join()
    if process.returncode or len(output["stdout"]) > 65536 or len(output["stderr"]) > 4096:
        raise ValueError("SSH bridge enrollment failed; check SSH access and the issuer on sendnix.de")
    try:
        response = json.loads(output["stdout"])
        if set(response) != {"ca", "certificate"} or not all(
            isinstance(response[field], str) for field in ("ca", "certificate")
        ):
            raise ValueError("Unexpected issuer response")
        if current[0] is not None and response["ca"].encode() != current[0]:
            raise ValueError("The issuer CA changed; existing bridge credentials were not changed")
        with tempfile.TemporaryDirectory(prefix="xkodr-bridge-enrollment-") as directory:
            temporary = [Path(directory) / name for name in ("ca", "cert", "key")]
            for path, data in zip(temporary, (
                response["ca"].encode(), response["certificate"].encode(),
                key.private_bytes(serialization.Encoding.PEM, serialization.PrivateFormat.PKCS8,
                                  serialization.NoEncryption()),
            )):
                path.write_bytes(data)
                os.chmod(path, 0o600)
            _credentials(home, *temporary)
            return setup_connector(home, origin, *temporary, managed_transport=current)
    except (TypeError, UnicodeError, json.JSONDecodeError) as error:
        raise ValueError("Invalid response from the bridge issuer") from error
