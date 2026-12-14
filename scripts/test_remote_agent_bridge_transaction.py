#!/usr/bin/env python3
"""Exercise durable publication and cleanup of bridge credentials."""

from pathlib import Path
import json
import tempfile

from xkodr_remote_agent import host_bridge_connector, host_bridge_transaction


def main():
    host_bridge_connector._credentials = lambda *args, **kwargs: None
    sync_directory = host_bridge_transaction._sync_directory
    observed = []

    def record_sync(directory):
        sync_directory(directory)
        transport = Path(directory)
        credentials = tuple(
            (transport / name).read_bytes() if (transport / name).exists() else None
            for name in host_bridge_transaction.NAMES
        )
        observed.append(
            (
                (transport / "issuer-pending.json").exists(),
                (transport / "issuer-managed.json").exists(),
                credentials,
            )
        )

    host_bridge_transaction._sync_directory = record_sync
    with tempfile.TemporaryDirectory(prefix="xkodr-bridge-transaction-") as directory:
        transport = Path(directory) / "bridge" / "transport"
        transport.mkdir(parents=True)
        credentials = (b"CA", b"CERT", b"KEY")
        host_bridge_transaction.install_managed(
            transport, (None, None, None), credentials
        )
        assert observed == [
            (True, False, (None, None, None)),
            (True, False, (None, None, None)),
            (True, True, credentials),
            (False, True, credentials),
        ], observed
        assert (
            tuple(
                (transport / name).read_bytes()
                for name in host_bridge_transaction.NAMES
            )
            == credentials
        )
        assert not (transport / "issuer-pending.json").exists()

        observed.clear()
        for name in (*host_bridge_transaction.NAMES, "issuer-managed.json"):
            (transport / name).unlink()
        pending = transport / "issuer-pending.json"
        pending.write_text(
            json.dumps(
                {
                    "old": [None, None, None],
                    "new": [value.decode("ascii") for value in credentials],
                }
            )
        )
        pending.chmod(0o600)
        host_bridge_transaction.recover_managed(transport)
        assert observed == [
            (True, False, (None, None, None)),
            (True, True, credentials),
            (False, True, credentials),
        ], observed
    print(
        "PASS: recovery first syncs an existing journal, then syncs credential "
        "replacement and journal removal"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
