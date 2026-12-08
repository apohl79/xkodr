#!/usr/bin/env python3

import errno
import hashlib
import json
import os
from pathlib import Path
import pty
import subprocess
import sys
import tempfile
import textwrap
import unittest
import zipfile


INSTALL_SCRIPT = Path(__file__).with_name("install.sh")
TAG = "v1.0.0"
VERSION = TAG.removeprefix("v")
TARGET = "aarch64-apple-darwin"
ASSET = f"xkodr-{TARGET}-{VERSION}.zip"


class InstallShTest(unittest.TestCase):
    def test_check_does_not_uninstall_or_migrate_legacy_xedoc(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            home = root / "home"
            home.mkdir()
            archive_path = root / "offline-package.zip"
            write_package_archive(archive_path)
            bin_dir = root / "fake-bin"
            bin_dir.mkdir()
            write_fake_platform(bin_dir / "uname")
            write_fake_launchctl(bin_dir / "launchctl")
            write_fake_brew(bin_dir / "brew")
            cleanup_log = root / "cleanup.log"
            brew_state = root / "brew-installed"
            brew_state.touch()
            install_bin = root / "install-bin"
            install_bin.mkdir()
            legacy_cli = install_bin / "xedoc"
            legacy_cli.write_text(
                '#!/bin/sh\nprintf \'stop:%s\\n\' "$XEDOC_HOME" >> "$XKODR_TEST_CLEANUP_LOG"\n',
                encoding="utf-8",
            )
            legacy_cli.chmod(0o755)
            launch_agent = home / "Library/LaunchAgents/com.xedoc.app-server.plist"
            launch_agent.parent.mkdir(parents=True)
            launch_agent.write_text("legacy launch agent\n", encoding="utf-8")
            legacy_app = home / "Applications/Xedoc.app"
            legacy_app.mkdir(parents=True)
            legacy_home = home / ".xedoc"
            legacy_home.mkdir()
            (legacy_home / "legacy-data").write_text("preserve me\n", encoding="utf-8")

            env = {
                **os.environ,
                "XKODR_INSTALL_DIR": str(install_bin),
                "XKODR_TEST_CLEANUP_LOG": str(cleanup_log),
                "XKODR_TEST_BREW_STATE": str(brew_state),
                "XKODR_TEST_BREW_LOG": str(root / "brew.log"),
                "XKODR_TEST_LAUNCHCTL_LOG": str(root / "launchctl.log"),
                "XKODR_NON_INTERACTIVE": "1",
                "HOME": str(home),
                "PATH": f"{bin_dir}:/usr/bin:/bin",
                "SHELL": "/bin/sh",
            }
            result = subprocess.run(
                [
                    "/bin/sh",
                    str(INSTALL_SCRIPT),
                    "--local-zip",
                    str(archive_path),
                    "--check",
                ],
                capture_output=True,
                check=False,
                env=env,
                text=True,
            )

            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertTrue(legacy_home.is_dir())
            self.assertTrue(launch_agent.is_file())
            self.assertTrue(legacy_app.is_dir())
            self.assertTrue(brew_state.is_file())
            self.assertFalse(cleanup_log.exists())
            self.assertFalse((root / "launchctl.log").exists())
            self.assertFalse((root / "brew.log").exists())

    def test_install_uninstalls_legacy_xedoc_and_repoints_compatibility_links(
        self,
    ) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            home = root / "home"
            home.mkdir()
            archive_path = root / "offline-package.zip"
            write_package_archive(archive_path)
            bin_dir = root / "fake-bin"
            bin_dir.mkdir()
            write_fake_platform(bin_dir / "uname")
            cleanup_log = root / "cleanup.log"
            brew_state = root / "brew-installed"
            brew_state.touch()

            install_bin = root / "install-bin"
            install_bin.mkdir()
            existing_xkodr = install_bin / "xkodr"
            write_fake_xkodr(existing_xkodr)
            existing_xkodr.chmod(0o755)
            legacy_cli = install_bin / "xedoc"
            legacy_cli.write_text(
                '#!/bin/sh\nprintf \'stop:%s\\n\' "$XEDOC_HOME" >> "$XKODR_TEST_CLEANUP_LOG"\n',
                encoding="utf-8",
            )
            legacy_cli.chmod(0o755)
            launch_agent = home / "Library/LaunchAgents/com.xedoc.app-server.plist"
            launch_agent.parent.mkdir(parents=True)
            launch_agent.write_text("legacy launch agent\n", encoding="utf-8")
            legacy_app = home / "Applications/Xedoc.app"
            legacy_app.mkdir(parents=True)
            (legacy_app / "Contents").mkdir()

            for startup_file in (home / ".zshrc", home / ".profile"):
                startup_file.write_text(
                    "keep this\n"
                    "# >>> Xedoc app-server installer >>>\n"
                    "xedoc app-server daemon start\n"
                    "# <<< Xedoc app-server installer <<<\n"
                    "keep this too\n",
                    encoding="utf-8",
                )
            legacy_home = home / ".xedoc"
            legacy_home.mkdir()
            (legacy_home / "legacy-data").write_text("preserve me\n", encoding="utf-8")
            xkodr_home = home / ".xkodr"
            xkodr_home.mkdir()
            (xkodr_home / "existing-data").write_text("keep me\n", encoding="utf-8")

            write_fake_launchctl(bin_dir / "launchctl")
            write_fake_brew(bin_dir / "brew")
            env = {
                **os.environ,
                "XKODR_INSTALL_DIR": str(install_bin),
                "XKODR_LOCAL_ZIP": str(archive_path),
                "XKODR_TEST_CLEANUP_LOG": str(cleanup_log),
                "XKODR_TEST_HOME_LOG": str(root / "xkodr-home.log"),
                "XKODR_TEST_REMOTE_AGENT_LOG": str(root / "remote-agent.log"),
                "XKODR_TEST_SESSION_LOG": str(root / "xkodr-session.log"),
                "XKODR_TEST_BREW_STATE": str(brew_state),
                "XKODR_TEST_BREW_LOG": str(root / "brew.log"),
                "XKODR_TEST_LAUNCHCTL_LOG": str(root / "launchctl.log"),
                "XKODR_NON_INTERACTIVE": "1",
                "XEDOC_HOME": f"{home}/tmp/../.xedoc//",
                "HOME": str(home),
                "PATH": f"{bin_dir}:/usr/bin:/bin",
                "SHELL": "/bin/sh",
            }
            env.pop("XKODR_HOME", None)

            result = subprocess.run(
                ["/bin/sh", str(INSTALL_SCRIPT), "--local-zip", str(archive_path)],
                capture_output=True,
                check=False,
                env=env,
                text=True,
            )

            backup_dirs = list(home.glob(".xedoc.backup-*"))
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertFalse(legacy_home.exists())
            self.assertEqual(len(backup_dirs), 1)
            self.assertEqual(
                (backup_dirs[0] / "legacy-data").read_text(encoding="utf-8"),
                "preserve me\n",
            )
            self.assertEqual(
                (xkodr_home / "existing-data").read_text(encoding="utf-8"),
                "keep me\n",
            )
            self.assertEqual(
                (root / "xkodr-home.log").read_text(encoding="utf-8").splitlines(),
                [str(xkodr_home)],
            )
            self.assertFalse((root / "xkodr-session.log").exists())
            self.assertFalse((root / "remote-agent.log").exists())
            self.assertNotIn("Remote-agent onboarding", result.stdout)
            self.assertNotIn("Configure a sendnix bridge", result.stdout)
            self.assertFalse(launch_agent.exists())
            self.assertFalse(legacy_app.exists())
            self.assertFalse(brew_state.exists())
            self.assertEqual(
                cleanup_log.read_text(encoding="utf-8"),
                f"stop:{home / '.xedoc'}\n",
            )
            self.assertEqual(
                (root / "launchctl.log").read_text(encoding="utf-8"),
                "bootout\n",
            )
            self.assertEqual(
                (root / "brew.log").read_text(encoding="utf-8").splitlines(),
                ["uninstall --cask xedoc", "untap apohl79/xedoc"],
            )
            for startup_file in (home / ".zshrc", home / ".profile"):
                contents = startup_file.read_text(encoding="utf-8")
                self.assertIn("keep this\n", contents)
                self.assertIn("keep this too\n", contents)
                self.assertNotIn("Xedoc app-server installer", contents)
            current_bin = xkodr_home / "packages/standalone/current/bin"
            self.assertEqual(
                os.readlink(install_bin / "xkodr"), str(current_bin / "xkodr")
            )
            self.assertEqual(
                os.readlink(install_bin / "xedoc"), str(current_bin / "xkodr")
            )
            self.assertEqual(
                os.readlink(install_bin / "xkodr-session"),
                str(current_bin / "xkodr-session"),
            )
            self.assertEqual(
                os.readlink(install_bin / "xedoc-session"),
                str(current_bin / "xkodr-session"),
            )
            self.assertEqual(
                os.readlink(install_bin / "xkodr-remote-agentd"),
                str(current_bin / "xkodr-remote-agentd"),
            )
            self.assertEqual(
                os.readlink(install_bin / "xedoc-remote-agentd"),
                str(current_bin / "xkodr-remote-agentd"),
            )

            rerun = run_local_package_installer(env, archive_path)

            self.assertEqual(rerun.returncode, 0, rerun.stderr)
            self.assertFalse(legacy_home.exists())
            self.assertEqual(len(list(home.glob(".xedoc.backup-*"))), 1)

            legacy_home.mkdir()
            (legacy_home / "late-data").write_text(
                "merge and preserve\n", encoding="utf-8"
            )
            env["XKODR_HOME"] = str(xkodr_home)
            second_rerun = run_local_package_installer(env, archive_path)

            self.assertEqual(second_rerun.returncode, 0, second_rerun.stderr)
            self.assertIn("Merged legacy Xkodr home", second_rerun.stdout)
            self.assertFalse(legacy_home.exists())
            self.assertEqual(len(list(home.glob(".xedoc.backup-*"))), 2)
            self.assertEqual(
                (xkodr_home / "late-data").read_text(encoding="utf-8"),
                "merge and preserve\n",
            )
            resolver_env = {
                **os.environ,
                "HOME": str(home),
                "PYTHONPATH": str(Path(__file__).resolve().parents[2] / "remote-agent"),
            }
            resolver_env.pop("XKODR_HOME", None)
            resolver_env.pop("XEDOC_HOME", None)
            resolved_home = subprocess.run(
                [
                    sys.executable,
                    "-c",
                    "from xkodr_remote_agent.user_home import resolve_user_home; "
                    "print(resolve_user_home())",
                ],
                capture_output=True,
                check=False,
                env=resolver_env,
                text=True,
            )
            self.assertEqual(resolved_home.returncode, 0, resolved_home.stderr)
            self.assertEqual(resolved_home.stdout.strip(), str(xkodr_home))

    def test_local_package_install_skips_github_requests(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            archive_path = root / "offline-package.zip"
            write_package_archive(archive_path)
            bin_dir = root / "fake-bin"
            bin_dir.mkdir()
            write_fake_curl(bin_dir / "curl")
            request_log = root / "requests.log"

            env = os.environ.copy()
            env.update(
                {
                    "XKODR_HOME": str(root / "xkodr-home"),
                    "XKODR_INSTALL_DIR": str(root / "install-bin"),
                    "XKODR_TEST_REQUEST_LOG": str(request_log),
                    "XKODR_NON_INTERACTIVE": "1",
                    "HOME": str(root / "home"),
                    "PATH": f"{bin_dir}:/usr/bin:/bin",
                    "SHELL": "/bin/sh",
                }
            )

            result = subprocess.run(
                ["/bin/sh", "-s", "--", "--local-zip", str(archive_path)],
                capture_output=True,
                check=False,
                cwd=root,
                env=env,
                input=INSTALL_SCRIPT.read_text(encoding="utf-8"),
                text=True,
            )

            install_bin = root / "install-bin"
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(
                os.readlink(install_bin / "xkodr"),
                str(root / "xkodr-home/packages/standalone/current/bin/xkodr"),
            )
            self.assertIn("Installing local package ZIP", result.stdout)
            self.assertIn("Skipping statusline script for local package", result.stdout)
            self.assertFalse(request_log.exists())

    def test_local_package_replaces_complete_same_version_install(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            archive_path = root / "offline-package.zip"
            write_package_archive(archive_path)
            env = local_package_install_env(root)

            initial_install = run_local_package_installer(env, archive_path)
            installed_xkodr = (
                root
                / "xkodr-home/packages/standalone/releases"
                / f"{VERSION}-{TARGET}/bin/xkodr"
            )
            installed_xkodr.write_text("#!/bin/sh\nprintf 'stale'\n", encoding="utf-8")
            installed_xkodr.chmod(0o755)

            reinstall = run_local_package_installer(env, archive_path)

            self.assertEqual(
                {
                    "returncodes": [initial_install.returncode, reinstall.returncode],
                    "installed_xkodr": installed_xkodr.read_text(encoding="utf-8"),
                    "reinstalled": "Installing local package ZIP" in reinstall.stdout,
                },
                {
                    "returncodes": [0, 0],
                    "installed_xkodr": fake_xkodr_content(),
                    "reinstalled": True,
                },
            )

    def test_experimental_local_package_install_creates_aliases(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            archive_path = root / "offline-package.zip"
            write_package_archive(archive_path)
            env = local_package_install_env(root)

            stable_result = run_local_package_installer(env, archive_path)
            result = run_local_package_installer(env, archive_path, experimental=True)

            standalone = root / "xkodr-home/packages/standalone"
            stable_release_dir = standalone / "releases" / f"{VERSION}-{TARGET}"
            experimental_release_dir = (
                standalone / "releases" / f"{VERSION}-{TARGET}-experimental"
            )
            self.assertEqual(
                {
                    "returncodes": [stable_result.returncode, result.returncode],
                    "current": os.readlink(standalone / "current"),
                    "experimental": os.readlink(standalone / "experimental"),
                    "xkodr": os.readlink(root / "install-bin/xkodr"),
                    "xkodr_experimental": os.readlink(
                        root / "install-bin/xkodr-experimental"
                    ),
                },
                {
                    "returncodes": [0, 0],
                    "current": str(stable_release_dir),
                    "experimental": str(experimental_release_dir),
                    "xkodr": str(standalone / "current/bin/xkodr"),
                    "xkodr_experimental": str(standalone / "experimental/bin/xkodr"),
                },
            )

    def test_experimental_install_requires_a_local_package(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            env = local_package_install_env(root)

            result = subprocess.run(
                ["/bin/sh", str(INSTALL_SCRIPT), "--experimental"],
                capture_output=True,
                check=False,
                env=env,
                text=True,
            )

            self.assertNotEqual(result.returncode, 0)
            self.assertIn("--experimental requires --local-zip", result.stderr)

    def test_package_install_creates_visible_xkodr_and_host_symlinks(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            archive_path = root / ASSET
            write_package_archive(archive_path)
            archive_digest = hashlib.sha256(archive_path.read_bytes()).hexdigest()
            bin_dir = root / "fake-bin"
            bin_dir.mkdir()
            write_fake_curl(bin_dir / "curl")

            env = os.environ.copy()
            env.update(
                {
                    "XKODR_RELEASE_REPO": "apohl79/codex",
                    "XKODR_RELEASE_TAG": TAG,
                    "XKODR_RELEASE_TARGET": TARGET,
                    "XKODR_HOME": str(root / "xkodr-home"),
                    "XKODR_INSTALL_DIR": str(root / "install-bin"),
                    "XKODR_TEST_ARCHIVE": str(archive_path),
                    "XKODR_TEST_METADATA_JSON": release_metadata(archive_digest),
                    "HOME": str(root / "home"),
                    "PATH": f"{bin_dir}:/usr/bin:/bin",
                    "SHELL": "/bin/sh",
                }
            )

            result = subprocess.run(
                ["/bin/sh", str(INSTALL_SCRIPT)],
                capture_output=True,
                check=False,
                env=env,
                text=True,
            )

            install_bin = root / "install-bin"
            release_dir = (
                root
                / "xkodr-home"
                / "packages"
                / "standalone"
                / "releases"
                / f"{VERSION}-{TARGET}"
            )
            self.assertEqual(
                {
                    "returncode": result.returncode,
                    "xkodr_link": os.readlink(install_bin / "xkodr"),
                    "session_link": os.readlink(install_bin / "xkodr-session"),
                    "xkodr_installed": (release_dir / "bin/xkodr").is_file(),
                },
                {
                    "returncode": 0,
                    "xkodr_link": str(
                        root / "xkodr-home/packages/standalone/current/bin/xkodr"
                    ),
                    "session_link": str(
                        root
                        / "xkodr-home/packages/standalone/current/bin/xkodr-session"
                    ),
                    "xkodr_installed": True,
                },
            )

    def test_saved_zshrc_choice_adds_app_server_startup(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            archive_path = root / ASSET
            write_package_archive(archive_path)
            archive_digest = hashlib.sha256(archive_path.read_bytes()).hexdigest()
            bin_dir = root / "fake-bin"
            bin_dir.mkdir()
            write_fake_curl(bin_dir / "curl")
            choice_path = root / "xkodr-home/app-server-daemon/zshrc-start"
            choice_path.parent.mkdir(parents=True)
            choice_path.write_text("enabled\n", encoding="utf-8")

            env = os.environ.copy()
            env.update(
                {
                    "XKODR_RELEASE_REPO": "apohl79/codex",
                    "XKODR_RELEASE_TAG": TAG,
                    "XKODR_RELEASE_TARGET": TARGET,
                    "XKODR_HOME": str(root / "xkodr-home"),
                    "XKODR_INSTALL_DIR": str(root / "install-bin"),
                    "XKODR_TEST_ARCHIVE": str(archive_path),
                    "XKODR_TEST_METADATA_JSON": release_metadata(archive_digest),
                    "HOME": str(root / "home"),
                    "PATH": f"{bin_dir}:/usr/bin:/bin",
                    "SHELL": "/bin/sh",
                }
            )
            (root / "home").mkdir()

            result = subprocess.run(
                ["/bin/sh", str(INSTALL_SCRIPT)],
                capture_output=True,
                check=False,
                env=env,
                text=True,
            )

            self.assertEqual(result.returncode, 0, result.stderr)
            zshrc = (root / "home/.zshrc").read_text(encoding="utf-8")
            expected_binary = root / "install-bin/xkodr"
            self.assertIn(
                f'"{expected_binary}" app-server daemon start',
                zshrc,
            )

    def test_streamed_installer_uses_the_latest_release(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            archive_path = root / ASSET
            write_package_archive(archive_path)
            archive_digest = hashlib.sha256(archive_path.read_bytes()).hexdigest()
            bin_dir = root / "fake-bin"
            bin_dir.mkdir()
            write_fake_curl(bin_dir / "curl")
            request_log = root / "requests.log"

            env = os.environ.copy()
            env.update(
                {
                    "XKODR_RELEASE_REPO": "apohl79/codex",
                    "XKODR_RELEASE_TARGET": TARGET,
                    "XKODR_HOME": str(root / "xkodr-home"),
                    "XKODR_INSTALL_DIR": str(root / "install-bin"),
                    "XKODR_TEST_ARCHIVE": str(archive_path),
                    "XKODR_TEST_METADATA_JSON": release_metadata(archive_digest),
                    "XKODR_TEST_REQUEST_LOG": str(request_log),
                    "HOME": str(root / "home"),
                    "PATH": f"{bin_dir}:/usr/bin:/bin",
                    "SHELL": "/bin/sh",
                }
            )

            result = subprocess.run(
                ["/bin/sh"],
                capture_output=True,
                check=False,
                cwd=root,
                env=env,
                input=INSTALL_SCRIPT.read_text(encoding="utf-8"),
                text=True,
            )

            self.assertEqual(
                {
                    "returncode": result.returncode,
                    "requests": request_log.read_text(encoding="utf-8").splitlines(),
                    "xkodr_link": os.readlink(root / "install-bin/xkodr"),
                    "statusline": (root / "xkodr-home/statusline.sh").read_text(
                        encoding="utf-8"
                    ),
                },
                {
                    "returncode": 0,
                    "requests": [
                        "https://api.github.com/repos/apohl79/codex/releases/latest",
                        f"https://api.github.com/repos/apohl79/codex/releases/tags/{TAG}",
                        f"https://github.com/apohl79/codex/releases/download/{TAG}/{ASSET}",
                        f"https://raw.githubusercontent.com/apohl79/codex/{TAG}/scripts/statusline.sh",
                    ],
                    "xkodr_link": str(
                        root / "xkodr-home/packages/standalone/current/bin/xkodr"
                    ),
                    "statusline": "#!/bin/sh\n",
                },
            )

    def test_existing_statusline_is_preserved(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            archive_path = root / ASSET
            write_package_archive(archive_path)
            archive_digest = hashlib.sha256(archive_path.read_bytes()).hexdigest()
            bin_dir = root / "fake-bin"
            bin_dir.mkdir()
            write_fake_curl(bin_dir / "curl")
            existing_statusline = root / "xkodr-home/statusline.sh"
            existing_statusline.parent.mkdir(parents=True)
            existing_statusline.write_text(
                "#!/bin/sh\n# user customization\n",
                encoding="utf-8",
            )

            env = os.environ.copy()
            env.update(
                {
                    "XKODR_RELEASE_REPO": "apohl79/codex",
                    "XKODR_RELEASE_TAG": TAG,
                    "XKODR_RELEASE_TARGET": TARGET,
                    "XKODR_HOME": str(root / "xkodr-home"),
                    "XKODR_INSTALL_DIR": str(root / "install-bin"),
                    "XKODR_TEST_ARCHIVE": str(archive_path),
                    "XKODR_TEST_METADATA_JSON": release_metadata(archive_digest),
                    "HOME": str(root / "home"),
                    "PATH": f"{bin_dir}:/usr/bin:/bin",
                    "SHELL": "/bin/sh",
                }
            )

            result = subprocess.run(
                ["/bin/sh", str(INSTALL_SCRIPT)],
                capture_output=True,
                check=False,
                env=env,
                text=True,
            )

            self.assertEqual(
                {
                    "returncode": result.returncode,
                    "statusline": existing_statusline.read_text(encoding="utf-8"),
                    "downloaded_statusline": "Downloading statusline script"
                    in result.stdout,
                },
                {
                    "returncode": 0,
                    "statusline": "#!/bin/sh\n# user customization\n",
                    "downloaded_statusline": False,
                },
            )

    def test_running_app_server_can_be_restarted_after_upgrade(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            archive_path = root / ASSET
            write_package_archive(archive_path)
            archive_digest = hashlib.sha256(archive_path.read_bytes()).hexdigest()
            bin_dir = root / "fake-bin"
            bin_dir.mkdir()
            write_fake_curl(bin_dir / "curl")
            install_bin = root / "install-bin"
            install_bin.mkdir()
            old_xkodr = root / "old-xkodr"
            write_fake_xkodr(old_xkodr)
            old_xkodr.chmod(0o755)
            os.symlink(old_xkodr, install_bin / "xkodr")
            app_server_choice_path = root / "xkodr-home/app-server-daemon/zshrc-start"
            app_server_choice_path.parent.mkdir(parents=True)
            app_server_choice_path.write_text("disabled\n", encoding="utf-8")
            restart_log = root / "app-server-restart.log"

            env = os.environ.copy()
            env.update(
                {
                    "XKODR_RELEASE_REPO": "apohl79/codex",
                    "XKODR_RELEASE_TAG": TAG,
                    "XKODR_RELEASE_TARGET": TARGET,
                    "XKODR_HOME": str(root / "xkodr-home"),
                    "XKODR_INSTALL_DIR": str(install_bin),
                    "XKODR_TEST_ARCHIVE": str(archive_path),
                    "XKODR_TEST_METADATA_JSON": release_metadata(archive_digest),
                    "XKODR_TEST_APP_SERVER_RUNNING": "1",
                    "XKODR_TEST_RESTART_LOG": str(restart_log),
                    "HOME": str(root / "home"),
                    "PATH": f"{bin_dir}:/usr/bin:/bin",
                    "SHELL": "/bin/sh",
                }
            )

            result = run_interactive_installer(env, "y\n")

            self.assertEqual(
                {
                    "returncode": result.returncode,
                    "prompt_seen": "Restart it to use the upgraded version?"
                    in result.stdout,
                    "restart_log": restart_log.read_text(encoding="utf-8"),
                },
                {
                    "returncode": 0,
                    "prompt_seen": True,
                    "restart_log": "restarted\n",
                },
            )

    def test_running_app_server_is_left_unchanged_when_restart_is_declined(
        self,
    ) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            archive_path = root / ASSET
            write_package_archive(archive_path)
            archive_digest = hashlib.sha256(archive_path.read_bytes()).hexdigest()
            bin_dir = root / "fake-bin"
            bin_dir.mkdir()
            write_fake_curl(bin_dir / "curl")
            install_bin = root / "install-bin"
            install_bin.mkdir()
            old_xkodr = root / "old-xkodr"
            write_fake_xkodr(old_xkodr)
            old_xkodr.chmod(0o755)
            os.symlink(old_xkodr, install_bin / "xkodr")
            app_server_choice_path = root / "xkodr-home/app-server-daemon/zshrc-start"
            app_server_choice_path.parent.mkdir(parents=True)
            app_server_choice_path.write_text("disabled\n", encoding="utf-8")
            restart_log = root / "app-server-restart.log"

            env = os.environ.copy()
            env.update(
                {
                    "XKODR_RELEASE_REPO": "apohl79/codex",
                    "XKODR_RELEASE_TAG": TAG,
                    "XKODR_RELEASE_TARGET": TARGET,
                    "XKODR_HOME": str(root / "xkodr-home"),
                    "XKODR_INSTALL_DIR": str(install_bin),
                    "XKODR_TEST_ARCHIVE": str(archive_path),
                    "XKODR_TEST_METADATA_JSON": release_metadata(archive_digest),
                    "XKODR_TEST_APP_SERVER_RUNNING": "1",
                    "XKODR_TEST_RESTART_LOG": str(restart_log),
                    "HOME": str(root / "home"),
                    "PATH": f"{bin_dir}:/usr/bin:/bin",
                    "SHELL": "/bin/sh",
                }
            )

            result = run_interactive_installer(env, "n\n")

            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn("Restart it to use the upgraded version?", result.stdout)
            self.assertFalse(restart_log.exists())

    def test_running_app_server_is_not_prompted_in_non_interactive_mode(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            archive_path = root / ASSET
            write_package_archive(archive_path)
            archive_digest = hashlib.sha256(archive_path.read_bytes()).hexdigest()
            bin_dir = root / "fake-bin"
            bin_dir.mkdir()
            write_fake_curl(bin_dir / "curl")
            install_bin = root / "install-bin"
            install_bin.mkdir()
            old_xkodr = root / "old-xkodr"
            write_fake_xkodr(old_xkodr)
            old_xkodr.chmod(0o755)
            os.symlink(old_xkodr, install_bin / "xkodr")
            app_server_choice_path = root / "xkodr-home/app-server-daemon/zshrc-start"
            app_server_choice_path.parent.mkdir(parents=True)
            app_server_choice_path.write_text("disabled\n", encoding="utf-8")
            restart_log = root / "app-server-restart.log"

            env = os.environ.copy()
            env.update(
                {
                    "XKODR_RELEASE_REPO": "apohl79/codex",
                    "XKODR_RELEASE_TAG": TAG,
                    "XKODR_RELEASE_TARGET": TARGET,
                    "XKODR_HOME": str(root / "xkodr-home"),
                    "XKODR_INSTALL_DIR": str(install_bin),
                    "XKODR_TEST_ARCHIVE": str(archive_path),
                    "XKODR_TEST_METADATA_JSON": release_metadata(archive_digest),
                    "XKODR_TEST_APP_SERVER_RUNNING": "1",
                    "XKODR_TEST_RESTART_LOG": str(restart_log),
                    "XKODR_NON_INTERACTIVE": "1",
                    "HOME": str(root / "home"),
                    "PATH": f"{bin_dir}:/usr/bin:/bin",
                    "SHELL": "/bin/sh",
                }
            )

            result = subprocess.run(
                ["/bin/sh", str(INSTALL_SCRIPT)],
                capture_output=True,
                check=False,
                env=env,
                text=True,
            )

            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertNotIn("Restart it to use the upgraded version?", result.stdout)
            self.assertIn("leaving it running in non-interactive mode", result.stdout)
            self.assertFalse(restart_log.exists())


def local_package_install_env(root: Path) -> dict[str, str]:
    bin_dir = root / "fake-bin"
    bin_dir.mkdir()
    write_fake_curl(bin_dir / "curl")
    return {
        **os.environ,
        "XKODR_HOME": str(root / "xkodr-home"),
        "XKODR_INSTALL_DIR": str(root / "install-bin"),
        "XKODR_NON_INTERACTIVE": "1",
        "HOME": str(root / "home"),
        "PATH": f"{bin_dir}:/usr/bin:/bin",
        "SHELL": "/bin/sh",
    }


def run_local_package_installer(
    env: dict[str, str], archive_path: Path, *, experimental: bool = False
) -> subprocess.CompletedProcess[str]:
    args = ["/bin/sh", str(INSTALL_SCRIPT), "--local-zip", str(archive_path)]
    if experimental:
        args.append("--experimental")
    return subprocess.run(
        args,
        capture_output=True,
        check=False,
        cwd=archive_path.parent,
        env=env,
        text=True,
    )


def run_interactive_installer(
    env: dict[str, str], response: str
) -> subprocess.CompletedProcess[str]:
    child_pid, master_fd = pty.fork()
    if child_pid == 0:
        os.execvpe("/bin/sh", ["/bin/sh", str(INSTALL_SCRIPT)], env)

    output_chunks: list[bytes] = []
    try:
        if response:
            os.write(master_fd, response.encode())
        while True:
            try:
                output = os.read(master_fd, 4096)
            except OSError as error:
                if error.errno == errno.EIO:
                    break
                raise
            if not output:
                break
            output_chunks.append(output)
    finally:
        os.close(master_fd)

    _, status = os.waitpid(child_pid, 0)
    return subprocess.CompletedProcess(
        ["/bin/sh", str(INSTALL_SCRIPT)],
        os.waitstatus_to_exitcode(status),
        b"".join(output_chunks).decode(),
        "",
    )


def write_package_archive(archive_path: Path) -> None:
    with zipfile.ZipFile(archive_path, "w") as archive:
        write_zip_text(
            archive,
            "xkodr-package.json",
            json.dumps(
                {
                    "layoutVersion": 2,
                    "version": VERSION,
                    "target": TARGET,
                    "variant": "xkodr",
                    "entrypoint": "bin/xkodr",
                    "resourcesDir": "xkodr-resources",
                    "pathDir": "xkodr-path",
                }
            )
            + "\n",
        )
        write_zip_text(
            archive,
            "bin/xkodr",
            fake_xkodr_content(),
            mode=0o755,
        )
        write_zip_text(
            archive,
            "bin/xkodr-session",
            '#!/bin/sh\nprintf \'%s\\n\' "$*" >> "$XKODR_TEST_SESSION_LOG"\n',
            mode=0o755,
        )
        write_zip_text(
            archive,
            "bin/xkodr-remote-agentd",
            "#!/bin/sh\n"
            'case "$1" in device-pairing) '
            'printf \'%s\\n\' "$*" >> "$XKODR_TEST_REMOTE_AGENT_LOG" ;; esac\n'
            "exit 0\n",
            mode=0o755,
        )
        write_zip_text(archive, "xkodr-path/rg", "#!/bin/sh\nexit 0\n", mode=0o755)


def write_fake_xkodr(path: Path) -> None:
    path.write_text(fake_xkodr_content(), encoding="utf-8")


def fake_xkodr_content() -> str:
    return textwrap.dedent(
        """\
        #!/bin/sh
        case "$*" in
          "app-server daemon version")
            if [ -n "${XKODR_TEST_HOME_LOG:-}" ]; then
              printf '%s\\n' "$XKODR_HOME" >> "$XKODR_TEST_HOME_LOG"
            fi
            [ "${XKODR_TEST_APP_SERVER_RUNNING:-}" = "1" ]
            ;;
          "app-server daemon stop")
            [ -z "${XEDOC_HOME:-}" ] || mkdir -p "$XEDOC_HOME"
            ;;
          "app-server daemon restart")
            if [ -n "${XKODR_TEST_RESTART_LOG:-}" ]; then
              printf 'restarted\\n' > "$XKODR_TEST_RESTART_LOG"
            fi
            ;;
          *)
            printf 'xkodr-cli 1.0.0\\n'
            ;;
        esac
        """
    )


def write_zip_text(
    archive: zipfile.ZipFile,
    name: str,
    content: str,
    *,
    mode: int = 0o644,
) -> None:
    info = zipfile.ZipInfo(name)
    info.external_attr = mode << 16
    archive.writestr(info, content)


def write_fake_curl(path: Path) -> None:
    path.write_text(
        textwrap.dedent(
            """\
            #!/bin/sh
            output=""
            url=""
            while [ "$#" -gt 0 ]; do
              case "$1" in
                -o)
                  output="$2"
                  shift
                  ;;
                https://*)
                  url="$1"
                  ;;
              esac
              shift
            done

            if [ -n "${XKODR_TEST_REQUEST_LOG:-}" ]; then
              printf '%s\\n' "$url" >> "$XKODR_TEST_REQUEST_LOG"
            fi

            case "$url" in
              https://api.github.com/*)
                printf '%s\\n' "$XKODR_TEST_METADATA_JSON"
                ;;
              https://github.com/*)
                cp "$XKODR_TEST_ARCHIVE" "$output"
                ;;
              https://raw.githubusercontent.com/*)
                printf '#!/bin/sh\\n' > "$output"
                ;;
              *)
                exit 22
                ;;
            esac
            """
        ),
        encoding="utf-8",
    )
    path.chmod(0o755)


def write_fake_platform(path: Path) -> None:
    path.write_text(
        "#!/bin/sh\n"
        'case "$1" in\n'
        "  -s) printf 'Darwin\\n' ;;\n"
        "  -m) printf 'arm64\\n' ;;\n"
        '  *) /usr/bin/uname "$@" ;;\n'
        "esac\n",
        encoding="utf-8",
    )
    path.chmod(0o755)


def write_fake_launchctl(path: Path) -> None:
    path.write_text(
        '#!/bin/sh\nprintf \'%s\\n\' "$1" >> "$XKODR_TEST_LAUNCHCTL_LOG"\n',
        encoding="utf-8",
    )
    path.chmod(0o755)


def write_fake_brew(path: Path) -> None:
    path.write_text(
        textwrap.dedent(
            """\
            #!/bin/sh
            case "$*" in
              "tap")
                printf 'apohl79/xedoc\\n'
                ;;
              "list --cask xedoc")
                [ -f "$XKODR_TEST_BREW_STATE" ]
                ;;
              "uninstall --cask xedoc")
                printf '%s\\n' "$*" >> "$XKODR_TEST_BREW_LOG"
                rm -f "$XKODR_TEST_BREW_STATE"
                ;;
              "untap apohl79/xedoc")
                printf '%s\\n' "$*" >> "$XKODR_TEST_BREW_LOG"
                ;;
            esac
            """
        ),
        encoding="utf-8",
    )
    path.chmod(0o755)


def release_metadata(archive_digest: str) -> str:
    return json.dumps(
        {
            "tag_name": TAG,
            "assets": [
                {
                    "name": ASSET,
                    "digest": f"sha256:{archive_digest}",
                }
            ],
        },
        indent=2,
    )


if __name__ == "__main__":
    unittest.main()
