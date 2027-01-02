"""Bonjour hints for secure Host GUIs, without changing their HTTPS identity."""

import ipaddress
import logging
import socket
import threading
import time
from urllib.parse import urlsplit

from .host_gui_discovery import _advertisable_origin


logger = logging.getLogger(__name__)
SERVICE_TYPE = "_xedoc-gui._tcp.local."


def _addresses() -> tuple[bytes, ...]:
    addresses = set()
    for family, probe in ((socket.AF_INET, "192.0.2.1"), (socket.AF_INET6, "2001:db8::1")):
        try:
            with socket.socket(family, socket.SOCK_DGRAM) as route:
                route.connect((probe, 9))
                addresses.add(ipaddress.ip_address(route.getsockname()[0]).packed)
        except OSError:
            continue
    return tuple(sorted(addresses))


class HostGuiBonjour:
    def __init__(self, hostname: str, origin: str) -> None:
        self.hostname = hostname
        self.origin = origin
        self._stopping = threading.Event()
        self._thread: threading.Thread | None = None

    def start(self) -> None:
        properties = {"origin": self.origin, "version": "1", "hostname": self.hostname}
        if not _advertisable_origin(self.origin) or any(
            len(f"{key}={value}".encode()) > 255 for key, value in properties.items()
        ):
            logger.warning(
                "Host GUI Bonjour unavailable: invalid or oversized HTTPS identity"
            )
            return
        if self._thread is not None:
            return
        self._stopping.clear()
        self._thread = threading.Thread(
            target=self._serve,
            args=(properties,),
            name="xkodr-host-gui-bonjour",
            daemon=True,
        )
        try:
            self._thread.start()
        except RuntimeError:
            self._thread = None
            logger.warning("Host GUI Bonjour could not start", exc_info=True)

    def stop(self) -> None:
        self._stopping.set()
        thread = self._thread
        if thread is not None:
            thread.join(timeout=10)
            if thread.is_alive():
                logger.warning(
                    "Host GUI Bonjour cleanup did not finish within 10 seconds"
                )
            else:
                self._thread = None

    def _serve(self, properties: dict[str, str]) -> None:
        try:
            from zeroconf import IPVersion, ServiceInfo, Zeroconf
        except ImportError:
            logger.warning(
                "Host GUI Bonjour unavailable: install the locked remote-agent dependencies"
            )
            return
        port = urlsplit(self.origin).port or 443
        instance = self.hostname.rstrip(".").replace(".", "-")[:48]
        name = f"{instance}-{port}.{SERVICE_TYPE}"
        # Never claim the machine's own `<hostname>.local`: mDNSResponder owns it
        # and answers a conflicting record by renaming the Mac to `<hostname>-N`.
        server = f"xkodr-{instance}-{port}.local."
        warned = False
        while not self._stopping.is_set():
            try:
                addresses = _addresses()
                if not addresses:
                    raise OSError("No active LAN address")
                announcement = Zeroconf(ip_version=IPVersion.All)
                try:
                    info = ServiceInfo(
                        SERVICE_TYPE,
                        name,
                        addresses=list(addresses),
                        port=port,
                        properties=properties,
                        server=server,
                    )
                    announcement.register_service(info, allow_name_change=True)
                    warned = False
                    deadline = time.monotonic() + 30
                    while not self._stopping.wait(5):
                        if _addresses() != addresses or time.monotonic() >= deadline:
                            break
                finally:
                    announcement.close()
                    # Zeroconf stops its private loop but never closes it, which
                    # leaks a kqueue and socketpair per announcement round.
                    if not announcement.loop.is_running():
                        announcement.loop.close()
            except Exception:
                if not warned:
                    logger.warning(
                        "Host GUI Bonjour announcement failed; retrying", exc_info=True
                    )
                    warned = True
                self._stopping.wait(5)
