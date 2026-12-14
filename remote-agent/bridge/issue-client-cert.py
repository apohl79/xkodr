#!/usr/bin/env python3
"""Issue a bridge transport client certificate from a host-generated CSR."""

import argparse
import json
import re
import secrets
import subprocess
import sys
import tempfile
from pathlib import Path

MAX_PEM_BYTES = 16 * 1024
CSR = re.compile(
    rb"\s*-----BEGIN CERTIFICATE REQUEST-----\s+"
    rb"[A-Za-z0-9+/=\r\n]+"
    rb"-----END CERTIFICATE REQUEST-----\s*"
)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--ca-cert", type=Path, required=True)
    parser.add_argument("--ca-key", type=Path, required=True)
    args = parser.parse_args()

    try:
        csr = sys.stdin.buffer.read(MAX_PEM_BYTES + 1)
        if len(csr) > MAX_PEM_BYTES or not CSR.fullmatch(csr):
            raise ValueError("invalid request")
        ca = args.ca_cert.read_bytes()
        if not ca or len(ca) > MAX_PEM_BYTES:
            raise ValueError("invalid CA")
        with tempfile.TemporaryDirectory(prefix="xkodr-bridge-issuer-") as directory:
            extensions = Path(directory) / "client.ext"
            extensions.write_text(
                "basicConstraints=critical,CA:FALSE\n"
                "keyUsage=critical,digitalSignature\n"
                "extendedKeyUsage=clientAuth\n",
                encoding="ascii",
            )
            result = subprocess.run(
                [
                    "openssl",
                    "x509",
                    "-req",
                    "-CA",
                    str(args.ca_cert),
                    "-CAkey",
                    str(args.ca_key),
                    "-set_serial",
                    str(secrets.randbits(159) + 1),
                    "-days",
                    "90",
                    "-sha256",
                    "-subj",
                    "/CN=Xkodr bridge connector",
                    "-extfile",
                    str(extensions),
                ],
                input=csr,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                check=True,
                timeout=15,
            )
        if not result.stdout or len(result.stdout) > MAX_PEM_BYTES:
            raise ValueError("invalid certificate")
        print(json.dumps({"ca": ca.decode("ascii"), "certificate": result.stdout.decode("ascii")}))
    except (OSError, UnicodeError, ValueError, subprocess.SubprocessError):
        print("Bridge certificate issuance failed.", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
