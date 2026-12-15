"""Bounded, untrusted address hints for certificate-pinned paired hosts."""

import secrets
import threading
import time

from .peer_discovery import DiscoveryCandidate
from .peer_probe import listening_addresses
from .peer_protocol import PeerEndpoint, PeerTarget
from .peer_state import PeerState, Relationship

PROBE_INTERVAL_SECONDS = 120.0


class PeerRelocation:
    def __init__(self, state: PeerState) -> None:
        self._state = state
        self._hints: dict[str, DiscoveryCandidate] = {}
        self._probed: dict[str, float] = {}
        self._lock = threading.Lock()

    def observe(self, record: DiscoveryCandidate) -> bool:
        relationship = self._state.relationship(record.host_id)
        if (
            relationship is None
            or relationship.status not in {"paired", "suspended"}
            or record.ttl_seconds == 0
            or not secrets.compare_digest(
                record.fingerprint, relationship.certificate.fingerprint
            )
            or record.endpoint.value == relationship.endpoint
        ):
            return False
        with self._lock:
            if len(self._hints) >= 128 and record.host_id not in self._hints:
                return False
            self._hints[record.host_id] = record
        return True

    def take(self, relationship: Relationship) -> PeerTarget | None:
        with self._lock:
            record = self._hints.pop(relationship.peer_host_id, None)
        if (
            record is None
            or not secrets.compare_digest(
                record.fingerprint, relationship.certificate.fingerprint
            )
        ):
            return None
        return PeerTarget(
            endpoint=record.endpoint,
            certificate=relationship.certificate,
        )

    def targets(self, relationship: Relationship) -> tuple[PeerTarget, ...]:
        """Prefer fresh discovery, then the saved route and a verified DNS name."""

        endpoint = PeerEndpoint.parse(relationship.endpoint)
        if endpoint.scheme != "tls":
            return (PeerTarget(endpoint=endpoint, certificate=relationship.certificate),)
        endpoints = [endpoint]
        hostname = self._state.verified_hostname(relationship.peer_host_id)
        if hostname is not None:
            endpoints.append(PeerEndpoint(host=hostname, port=endpoint.port))
        hint = self.take(relationship)
        if hint is not None:
            endpoints.insert(0, hint.endpoint)
        return tuple(
            PeerTarget(
                endpoint=destination,
                certificate=relationship.certificate,
            )
            for destination in dict.fromkeys(endpoints)
        )

    def probe_targets(self, relationship: Relationship) -> tuple[PeerTarget, ...]:
        """Last resort when every saved route failed: scan the LAN, rate limited.

        This needs neither DNS nor multicast. The pinned certificate still
        decides whether a listening address is really the paired host.
        """

        endpoint = PeerEndpoint.parse(relationship.endpoint)
        if endpoint.scheme != "tls":
            return ()
        now = time.monotonic()
        with self._lock:
            last = self._probed.get(relationship.peer_host_id)
            if last is not None and now - last < PROBE_INTERVAL_SECONDS:
                return ()
            self._probed[relationship.peer_host_id] = now
        return tuple(
            PeerTarget(
                endpoint=PeerEndpoint(host=address, port=endpoint.port),
                certificate=relationship.certificate,
            )
            for address in listening_addresses(endpoint.port)
            if address != endpoint.host
        )
