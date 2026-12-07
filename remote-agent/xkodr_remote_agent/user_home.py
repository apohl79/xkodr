"""Shared home-directory selection for Xkodr runtime components."""

import os
from pathlib import Path


def resolve_user_home(value: str | os.PathLike[str] | None = None) -> Path:
    if value is not None:
        return Path(value)

    for variable in ("XKODR_HOME", "XEDOC_HOME"):
        raw = os.environ.get(variable)
        if raw:
            return Path(raw)

    legacy_home = Path.home() / ".xedoc"
    xkodr_home = Path.home() / ".xkodr"
    if not legacy_home.is_dir():
        return xkodr_home
    if os.path.lexists(xkodr_home):
        raise FileExistsError(
            f"Both {legacy_home} and {xkodr_home} exist; move or merge their "
            "contents before launching Xkodr"
        )

    marker = legacy_home / ".xkodr-home-migration-pending"
    try:
        marker.touch(exist_ok=False)
    except FileExistsError:
        if not marker.is_file():
            raise
    legacy_home.rename(xkodr_home)
    return xkodr_home
