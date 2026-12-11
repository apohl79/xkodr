#!/usr/bin/env python3
"""Verify the scheduler installer against real Linux user systemd."""

import datetime as dt
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


INSTALLER = (
    Path(__file__).resolve().parents[1]
    / "xkodr-rs/skills/src/assets/samples/schedule-session/scripts/create_job.py"
)


def systemctl(*args):
    return subprocess.run(
        ["systemctl", "--user", *args],
        check=True,
        capture_output=True,
        text=True,
    ).stdout.strip()


def main():
    if sys.platform != "linux":
        raise SystemExit("This acceptance scenario requires Linux user systemd.")
    systemctl("show-environment")
    with tempfile.TemporaryDirectory(prefix="xkodr-scheduler-") as directory:
        root = Path(directory)
        home = root / "home"
        binary = home / "packages/standalone/current/bin/xkodr"
        binary.parent.mkdir(parents=True)
        # A test timer must never submit an agent task, even if it fires.
        binary.symlink_to(shutil.which("false") or "/usr/bin/false")
        cwd = root / "scheduler project" / "100%-$literal"
        cwd.mkdir(parents=True)
        env = {**os.environ, "XKODR_HOME": str(home)}
        command = [
            sys.executable,
            str(INSTALLER),
            "--name",
            "systemd-acceptance",
            "--task",
            "Native scheduler acceptance only.",
            "--mode",
            "fresh",
            "--cwd",
            str(cwd),
            "--catch-up",
            "skip",
            "--platform",
            "linux",
        ]
        for schedule in ("every-2h", "custom"):
            options = ["--schedule", schedule]
            if schedule == "custom":
                options += [
                    "--calendar-json",
                    '[{"Hour":9,"Minute":15,"Weekday":0}]',
                ]
            result = subprocess.run(
                [*command, *options, "--dry-run"],
                env=env,
                check=True,
                capture_output=True,
                text=True,
            )
            rendered = json.loads(result.stdout)
            label = rendered["label"]
            service_text, timer_text = rendered["manifest"].split(
                f"--- {label}.timer ---\n"
            )
            service = root / f"{label}.service"
            timer = root / f"{label}.timer"
            service.write_text(service_text.removeprefix(f"--- {label}.service ---\n"))
            timer.write_text(timer_text)
            subprocess.run(
                ["systemd-analyze", "--user", "verify", str(service), str(timer)],
                check=True,
            )
            for line in timer_text.splitlines():
                if line.startswith("OnCalendar="):
                    subprocess.run(
                        ["systemd-analyze", "calendar", line.split("=", 1)[1]],
                        check=True,
                        capture_output=True,
                    )
            print(f"PASS: {schedule} calendar and native unit verification")

        future = dt.datetime.now() + dt.timedelta(hours=12)
        schedule = json.dumps(
            [
                {
                    "Hour": future.hour,
                    "Minute": future.minute,
                    "Weekday": future.weekday(),
                }
            ]
        )
        unit_dir = Path.home() / ".config/systemd/user"
        label = None
        try:
            result = subprocess.run(
                [*command, "--schedule", "custom", "--calendar-json", schedule],
                env=env,
                check=True,
                capture_output=True,
                text=True,
            )
            label = json.loads(result.stdout)["label"]
            assert systemctl("is-active", f"{label}.timer") == "active"
            assert systemctl("is-enabled", f"{label}.timer") == "enabled"
            assert systemctl(
                "show", f"{label}.service", "--property=WorkingDirectory", "--value"
            ) == str(cwd)
            assert (
                systemctl(
                    "show",
                    f"{label}.service",
                    "--property=ExecMainStartTimestamp",
                    "--value",
                )
                == ""
            )
            print("PASS: future timer active; exact working path; service never ran")
        finally:
            if label is not None:
                systemctl("disable", "--now", f"{label}.timer")
                (unit_dir / f"{label}.timer").unlink()
                (unit_dir / f"{label}.service").unlink()
                systemctl("daemon-reload")

        invalid_cwd = root / "invalid\nWorkingDirectory=relative"
        invalid_cwd.mkdir()
        failed_command = command.copy()
        failed_command[failed_command.index("--cwd") + 1] = str(invalid_cwd)
        completed_jobs = set((home / "scheduled-sessions").iterdir())
        failed = subprocess.run(
            [*failed_command, "--schedule", "every-2h"],
            env=env,
            capture_output=True,
            text=True,
        )
        assert failed.returncode == 1, failed.stdout + failed.stderr
        assert "systemd-analyze" in failed.stderr, failed.stderr
        assert set((home / "scheduled-sessions").iterdir()) == completed_jobs
        print("PASS: invalid unit rejected before registration; job artifacts removed")


if __name__ == "__main__":
    main()
