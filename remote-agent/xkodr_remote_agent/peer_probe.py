"""Bounded TCP probe of the local private subnets for a paired host that moved.

The probe only finds addresses that accept a connection. Identity is decided
afterwards by pinned TLS, so a hit is an untrusted address hint, never a peer.
"""

from concurrent.futures import ThreadPoolExecutor
from itertools import repeat
import ipaddress
import socket

from .lan_interfaces import ipv4_addresses


MAX_PROBE_ADDRESSES = 1024
MAX_PROBE_HITS = 8
PROBE_WORKERS = 64
PROBE_TIMEOUT_SECONDS = 0.5


def listening_addresses(port: int) -> tuple[str, ...]:
    """Return private /24 addresses near this host that accept TCP on ``port``."""

    candidates: dict[str, None] = {}
    for address in sorted(ipv4_addresses()):
        ip = ipaddress.IPv4Address(address)
        if not ip.is_private or ip.is_loopback or ip.is_link_local:
            continue
        for neighbour in ipaddress.ip_network(f"{address}/24", strict=False).hosts():
            candidates[str(neighbour)] = None
    addresses = list(candidates)[:MAX_PROBE_ADDRESSES]
    with ThreadPoolExecutor(max_workers=PROBE_WORKERS) as pool:
        accepted = pool.map(_accepts, addresses, repeat(port))
        return tuple(address for address, ok in zip(addresses, accepted) if ok)[
            :MAX_PROBE_HITS
        ]


def _accepts(address: str, port: int) -> bool:
    try:
        with socket.create_connection((address, port), timeout=PROBE_TIMEOUT_SECONDS):
            return True
    except OSError:
        return False
