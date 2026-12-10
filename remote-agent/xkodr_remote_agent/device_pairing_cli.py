"""Accept a desktop device invitation for the local agent."""

import base64
import json
from pathlib import Path
import re
import socket

from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec

from .gui_peer_transport import GuiPeerTransport, _trust
from .ipc import LocalIpcClient


def accept_invitation(
    home: Path, invitation: str, *, name: str | None = None,
    identity_file: str | None = None, known_hosts_file: str | None = None,
    identities_only: bool = True,
    expected_fingerprint: str,
) -> dict:
    """Enroll a fresh device identity and pair its agent through local IPC."""
    encoded = invitation.strip()
    if len(encoded) > 16384 or not re.fullmatch(r"[A-Za-z0-9_-]+={0,2}", encoded):
        raise ValueError("Invalid host invitation")
    try:
        value = json.loads(base64.b64decode(
            encoded + "=" * (-len(encoded) % 4), altchars=b"-_", validate=True
        ))
        if not isinstance(value, dict) or type(value.get("version")) is not int or value["version"] != 1:
            raise ValueError("Invalid host invitation")
        trust = _trust({key: value[key] for key in ("origin", "serverCA", "serverCertificate")})
        actual_fingerprint = x509.load_der_x509_certificate(
            base64.b64decode(value["serverCertificate"], validate=True)
        ).fingerprint(hashes.SHA256()).hex(":")
        if actual_fingerprint.lower() != expected_fingerprint.lower():
            raise ValueError("Host certificate fingerprint does not match; do not pair")
        token = value["token"]
        route = value.get("route") or "direct"
        if (
            not isinstance(token, str) or not re.fullmatch(r"[A-Za-z0-9_-]{43}", token)
            or route not in ("direct", "bridge", "ssh")
        ):
            raise ValueError("Invalid host invitation")
    except (KeyError, TypeError, UnicodeDecodeError, json.JSONDecodeError) as error:
        raise ValueError("Invalid host invitation") from error

    ssh = None
    if route == "ssh":
        from .ssh_tunnel import _normalize_config

        if not isinstance(value.get("ssh"), dict):
            raise ValueError("Invalid SSH tunnel invitation")
        ssh = dict(value["ssh"])
        if identity_file is not None:
            ssh["identityFile"] = str(identity_file)
        if known_hosts_file is not None:
            ssh["knownHostsFile"] = str(known_hosts_file)
        ssh["identitiesOnly"] = identities_only
        _normalize_config(ssh)
    elif identity_file is not None or known_hosts_file is not None:
        raise ValueError("SSH settings require an SSH tunnel invitation")

    name = name if name is not None else socket.gethostname()
    if not isinstance(name, str) or not 1 <= len(name) <= 64 or any(ord(char) < 32 for char in name):
        raise ValueError("Device name must be 1 to 64 printable characters")
    client = LocalIpcClient(
        xkodr_home=home, max_message_bytes=64 * 1024, max_result_bytes=64 * 1024,
        timeout_seconds=60,
    )
    client.handshake()
    key = ec.generate_private_key(ec.SECP256R1())
    public = base64.b64encode(key.public_key().public_bytes(
        serialization.Encoding.X962, serialization.PublicFormat.UncompressedPoint
    )).decode()
    proof = f"xedoc-device-enroll-v1\n{trust['origin']}\n{token}\n{public}\n{name}"
    signature = base64.b64encode(key.sign(proof.encode(), ec.ECDSA(hashes.SHA256()))).decode()
    credentials = {"trust": trust}
    if ssh is not None:
        credentials["ssh"] = ssh
    result = GuiPeerTransport(home, None)._request(
        credentials, "/api/device/enroll",
        {"token": token, "publicKey": public, "signature": signature, "name": name}, 60,
    )
    try:
        certificate = result["certificate"]
        cert = x509.load_der_x509_certificate(base64.b64decode(certificate, validate=True))
        actual = cert.public_key().public_bytes(
            serialization.Encoding.X962, serialization.PublicFormat.UncompressedPoint
        )
        if actual != base64.b64decode(public):
            raise ValueError("Enrollment certificate does not match the device key")
    except (KeyError, TypeError) as error:
        raise ValueError("Invalid enrollment response") from error
    private_key = base64.b64encode(key.private_bytes(
        serialization.Encoding.DER, serialization.PrivateFormat.PKCS8,
        serialization.NoEncryption(),
    )).decode()
    params = {
        "trust": trust, "certificate": certificate, "privateKey": private_key, "route": route,
    }
    if ssh is not None:
        params["ssh"] = ssh
    return client.call("host/pair-device", params)
