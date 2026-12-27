"""Git worktree paths used for host project session association."""

import os
from pathlib import Path
import stat
import subprocess


def _git_worktrees(directory: Path) -> list[Path] | None:
    """Return Git's worktree list, or None when Git could not answer."""
    try:
        result = subprocess.run(
            ["git", "-C", str(directory), "worktree", "list", "--porcelain", "-z"],
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            timeout=2,
            check=False,
        )
        if result.returncode != 0:
            return None
        records = result.stdout.split(b"\0\0")
        # A bare repository has no main working directory to group sessions under.
        if b"bare" in records[0].split(b"\0"):
            return [directory]
        paths = [
            Path(os.path.realpath(os.fsdecode(field[len(b"worktree ") :])))
            for record in records
            for field in record.split(b"\0")
            if field.startswith(b"worktree ")
        ]
        return paths if directory in paths else [directory]
    except (OSError, subprocess.TimeoutExpired, ValueError):
        return None


def project_worktrees(directory: Path) -> list[Path]:
    if not (directory / ".git").exists():
        return [directory]
    return _git_worktrees(directory) or [directory]


# Session lists resolve every session directory on each refresh. A linked
# worktree's main project only changes when its `.git` file is rewritten.
_MAIN_PROJECTS: dict[Path, tuple[tuple[int, int], Path]] = {}


def main_project(directory: Path) -> Path:
    try:
        info = (directory / ".git").stat()
    except (OSError, ValueError):
        return directory
    if not stat.S_ISREG(info.st_mode):
        return directory
    identity = (info.st_ino, info.st_mtime_ns)
    cached = _MAIN_PROJECTS.get(directory)
    if cached is not None and cached[0] == identity:
        return cached[1]
    worktrees = _git_worktrees(directory)
    if not worktrees:
        return directory
    _MAIN_PROJECTS[directory] = (identity, worktrees[0])
    return worktrees[0]
