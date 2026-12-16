"""Command line entry point for the `xkodr-acp` ACP agent."""

from __future__ import annotations

import argparse
from pathlib import Path
import sys
import tomllib
from typing import Any

from scripts.session_script_sdk import RpcError

from .agent import Agent
from .appserver import AppServerClient
from .session import Options

VERSION = "1.0.0"


def _config_override(text: str) -> tuple[str, Any]:
    key, separator, value = text.partition("=")
    if not separator or not key:
        raise argparse.ArgumentTypeError("expected key=value")
    try:
        return key, tomllib.loads(f"v = {value}")["v"]
    except tomllib.TOMLDecodeError:
        return key, value


def parse_args(arguments: list[str]) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        prog="xkodr-acp",
        description="ACP agent for a running shared Xkodr app-server (JSON-RPC on stdio).",
    )
    parser.add_argument("--socket", type=Path, help="app-server control socket "
                        "(default: $XKODR_HOME/app-server-control/app-server-control.sock)")
    parser.add_argument("--url", help="ws://HOST:PORT app-server endpoint instead of a socket")
    parser.add_argument("-m", "--model", help="required model; turns fail on any other route")
    parser.add_argument("--model-provider", help="required model provider")
    parser.add_argument("-a", "--ask-for-approval", dest="approval",
                        choices=["untrusted", "on-request", "never"])
    parser.add_argument("-s", "--sandbox", choices=["read-only", "workspace-write", "danger-full-access"])
    parser.add_argument("--dangerously-bypass-approvals-and-sandbox", action="store_true")
    parser.add_argument("-c", "--config", dest="config", action="append", default=[],
                        type=_config_override, metavar="key=value",
                        help="thread config override (TOML value)")
    return parser.parse_args(arguments)


def main(arguments: list[str]) -> int:
    args = parse_args(arguments)
    sys.stdin.reconfigure(encoding="utf-8")
    sys.stdout.reconfigure(encoding="utf-8", newline="\n")
    approval, sandbox = args.approval, args.sandbox
    if args.dangerously_bypass_approvals_and_sandbox:
        approval, sandbox = "never", "danger-full-access"
    options = Options(
        model=args.model,
        provider=args.model_provider,
        approval_policy=approval,
        sandbox=sandbox,
        config=dict(args.config),
    )
    try:
        app = AppServerClient.connect(
            socket_path=args.socket, url=args.url, client_version=VERSION
        )
    except RpcError as error:
        print(f"xkodr-acp: {error}", file=sys.stderr)
        return 1
    Agent(app, options, VERSION, sys.stdin, sys.stdout).serve()
    return 0
