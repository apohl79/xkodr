#!/bin/sh

set -eu

RELEASE_REPO="${XKODR_RELEASE_REPO:-apohl79/xkodr}"
RELEASE_TAG="${XKODR_RELEASE_TAG:-}"
RELEASE_TARGET="${XKODR_RELEASE_TARGET:-}"
LOCAL_ZIP="${XKODR_LOCAL_ZIP:-}"
BIN_DIR="${XKODR_INSTALL_DIR:-$HOME/.local/bin}"
BIN_PATH="$BIN_DIR/xedoc"
XKODR_BIN_PATH="$BIN_DIR/xkodr"
EXPERIMENTAL_BIN_PATH="$BIN_DIR/xedoc-experimental"
EXPERIMENTAL_XKODR_BIN_PATH="$BIN_DIR/xkodr-experimental"
SESSION_CONTROL_BIN_PATH="$BIN_DIR/xkodr-session"
EXPERIMENTAL_SESSION_CONTROL_BIN_PATH="$BIN_DIR/xkodr-session-experimental"
REMOTE_AGENT_BIN_PATH="$BIN_DIR/xkodr-remote-agentd"
ACP_BIN_PATH="$BIN_DIR/xkodr-acp"
normalize_path() {
  printf '%s\n' "$1" | awk '
    {
      absolute = substr($0, 1, 1) == "/"
      count = split($0, components, "/")
      for (i = 1; i <= count; i++) {
        component = components[i]
        if (component == "" || component == ".") {
          continue
        }
        if (component == "..") {
          if (size > 0 && stack[size] != "..") {
            delete stack[size--]
          } else if (!absolute) {
            stack[++size] = component
          }
          continue
        }
        stack[++size] = component
      }
      result = absolute ? "/" : ""
      for (i = 1; i <= size; i++) {
        result = result (result == "/" || result == "" ? "" : "/") stack[i]
      }
      print (result == "" ? "." : result)
    }
  '
}
LEGACY_HOME_PATH="$(normalize_path "$HOME/.xedoc")"
if [ -n "${XKODR_HOME:-}" ]; then
  XKODR_HOME_DIR="$XKODR_HOME"
elif [ -n "${XEDOC_HOME:-}" ]; then
  normalized_xedoc_home="$(normalize_path "$XEDOC_HOME")"
  if [ "$normalized_xedoc_home" = "$LEGACY_HOME_PATH" ]; then
    XKODR_HOME_DIR="$HOME/.xkodr"
  else
    XKODR_HOME_DIR="$XEDOC_HOME"
  fi
else
  XKODR_HOME_DIR="$HOME/.xkodr"
fi

repair_legacy_home_paths() {
  # Host configs written before the rename keep absolute ~/.xedoc/ paths after the home is renamed.
  for config_file in \
    remote-agent/bootstrap.toml \
    host-gui/server.json \
    bridge/host-gui/server.json \
    bridge/connector/connector.json; do
    [ -f "$XKODR_HOME_DIR/$config_file" ] || continue
    grep -qF "$HOME/.xedoc/" "$XKODR_HOME_DIR/$config_file" || continue
    sed "s|$HOME/\.xedoc/|$XKODR_HOME_DIR/|g" "$XKODR_HOME_DIR/$config_file" \
      >"$XKODR_HOME_DIR/$config_file.xkodr-migration.$$" &&
      mv "$XKODR_HOME_DIR/$config_file.xkodr-migration.$$" "$XKODR_HOME_DIR/$config_file" ||
      die "Could not rewrite legacy home paths in $XKODR_HOME_DIR/$config_file."
    printf '==> Repaired legacy Xedoc paths in %s\n' "$XKODR_HOME_DIR/$config_file"
  done
}

migrate_legacy_home() {
  migration_state="$HOME/.xkodr-installer-migration-incomplete"
  if [ -e "$migration_state" ] || [ -L "$migration_state" ]; then
    die "An earlier home migration was interrupted. Inspect $migration_state and its listed homes before retrying."
  fi
  normalized_xkodr_home="$(normalize_path "$XKODR_HOME_DIR")"
  if [ "$normalized_xkodr_home" = "$LEGACY_HOME_PATH" ]; then
    printf 'Error: XKODR_HOME cannot point to the legacy home %s\n' "$HOME/.xedoc" >&2
    exit 1
  fi
  migration_complete_marker="$XKODR_HOME_DIR/.xedoc-home-migration-complete"
  if [ -e "$migration_complete_marker" ] || [ -L "$migration_complete_marker" ]; then
    [ -f "$migration_complete_marker" ] || {
      printf 'Error: %s is not a regular file\n' "$migration_complete_marker" >&2
      exit 1
    }
    [ -d "$HOME/.xedoc" ] || {
      repair_legacy_home_paths
      return 0
    }
  fi

  if [ -d "$HOME/.xedoc" ]; then
    legacy_home="$HOME/.xedoc"
    marker="$legacy_home/.xkodr-home-migration-pending"
    if [ -e "$marker" ]; then
      [ -f "$marker" ] || {
        printf 'Error: %s is not a regular file\n' "$marker" >&2
        exit 1
      }
    else
      : >"$marker"
    fi

    rebase_legacy_home_symlinks() {
      home_root="$1"
      old_home="$2"
      new_home="$3"
      find "$home_root" -type l -exec sh -c '
        old_home=$1
        new_home=$2
        shift 2
        for link_path do
          link_target=$(readlink "$link_path") || exit 1
          case "$link_target" in
            "$old_home"/*)
              new_target="$new_home/${link_target#"$old_home"/}"
              temp_link="$link_path.xkodr-migration.$$"
              ln -s "$new_target" "$temp_link" || exit 1
              mv -f "$temp_link" "$link_path" || exit 1
              ;;
          esac
        done
      ' sh "$old_home" "$new_home" {} + || {
        printf 'Error: could not update legacy home symlinks under %s\n' "$home_root" >&2
        exit 1
      }
    }

    require_command rsync
    timestamp="$(date -u +%Y%m%dT%H%M%SZ)"
    previous_home=""
    backup="$HOME/.xedoc.backup-$timestamp-$$"
    [ ! -e "$backup" ] && [ ! -L "$backup" ] || die "Backup already exists: $backup"
    if [ -e "$XKODR_HOME_DIR" ] || [ -L "$XKODR_HOME_DIR" ]; then
      [ -d "$XKODR_HOME_DIR" ] || {
        printf 'Error: %s exists and is not a directory\n' "$XKODR_HOME_DIR" >&2
        exit 1
      }
      previous_home="$XKODR_HOME_DIR.backup-$timestamp-$$"
      [ ! -e "$previous_home" ] && [ ! -L "$previous_home" ] ||
        die "Backup already exists: $previous_home"
    fi
    (set -C; printf 'legacy=%s\ncurrent=%s\nprevious=%s\nbackup=%s\n' \
      "$legacy_home" "$XKODR_HOME_DIR" "$previous_home" "$backup" >"$migration_state") ||
      die "Could not record migration state at $migration_state."
    [ -z "$previous_home" ] || mv "$XKODR_HOME_DIR" "$previous_home"
    if ! mv "$legacy_home" "$XKODR_HOME_DIR"; then
      [ -z "$previous_home" ] || mv "$previous_home" "$XKODR_HOME_DIR"
      rm -f "$migration_state"
      die "Could not rename $legacy_home to $XKODR_HOME_DIR."
    fi
    printf '==> Backing up legacy Xedoc home to %s\n' "$backup"
    mkdir "$backup"
    rsync -a --progress --exclude='/packages/' "$XKODR_HOME_DIR/" "$backup/" ||
      die "Backup failed; the migrated home remains at $XKODR_HOME_DIR."
    rebase_legacy_home_symlinks "$XKODR_HOME_DIR" "$legacy_home" "$XKODR_HOME_DIR"
    repair_legacy_home_paths
    if [ -n "$previous_home" ]; then
      printf '==> Merging missing files from %s\n' "$previous_home"
      (
        cd "$XKODR_HOME_DIR"
        find . -type f \( -name '*-wal' -o -name '*-shm' -o -name '*-journal' \) -exec sh -c '
          previous=$1
          shift
          for sidecar do
            case "$sidecar" in
              *-wal) database=${sidecar%-wal} ;;
              *-shm) database=${sidecar%-shm} ;;
              *-journal) database=${sidecar%-journal} ;;
            esac
            if [ ! -e "$database" ] && [ -f "$previous/$database" ]; then
              printf "Error: orphan database sidecar %s prevents a safe merge.\n" "$sidecar" >&2
              exit 1
            fi
          done
        ' sh "$previous_home" {} +
      ) || die "Cannot safely merge the previous Xkodr home."
      (
        cd "$previous_home"
        find . -type f \( -name '*-wal' -o -name '*-shm' -o -name '*-journal' \) -exec sh -c '
          destination=$1
          shift
          for sidecar do
            case "$sidecar" in
              *-wal) database=${sidecar%-wal} ;;
              *-shm) database=${sidecar%-shm} ;;
              *-journal) database=${sidecar%-journal} ;;
            esac
            if [ -f "$database" ] && [ ! -e "$destination/$database" ] && [ ! -L "$destination/$database" ]; then
              rsync -a --relative --ignore-existing --progress "$sidecar" "$destination/" || exit 1
            fi
          done
        ' sh "$XKODR_HOME_DIR" {} +
      ) || die "SQLite sidecar merge failed; the previous Xkodr home remains at $previous_home."
      rsync -a --ignore-existing --exclude='*-wal' --exclude='*-shm' --exclude='*-journal' --progress "$previous_home/" "$XKODR_HOME_DIR/" ||
        die "Merge failed; the previous Xkodr home remains at $previous_home."
    fi
    rm -f "$migration_state"
  fi
  mkdir -p "$XKODR_HOME_DIR"
  : >"$migration_complete_marker"
}

remove_legacy_startup_blocks() {
  for startup_file in \
    "$HOME/.zshrc" \
    "$HOME/.zprofile" \
    "$HOME/.bashrc" \
    "$HOME/.bash_profile" \
    "$HOME/.profile"; do
    [ -f "$startup_file" ] || continue
    tmp_startup_file="$startup_file.xkodr-migration.$$"
    if awk '
      BEGIN { in_block = 0; found_begin = 0; found_end = 0 }
      $0 == "# >>> Xedoc app-server installer >>>" {
        in_block = 1
        found_begin = 1
        next
      }
      in_block && $0 == "# <<< Xedoc app-server installer <<<" {
        in_block = 0
        found_end = 1
        next
      }
      !in_block { print }
      END { if (in_block || found_begin != found_end) exit 2 }
    ' "$startup_file" >"$tmp_startup_file"; then
      if ! cmp -s "$startup_file" "$tmp_startup_file"; then
        chmod --reference="$startup_file" "$tmp_startup_file" 2>/dev/null ||
          chmod "$(stat -f '%Lp' "$startup_file" 2>/dev/null || stat -c '%a' "$startup_file")" "$tmp_startup_file"
        mv "$tmp_startup_file" "$startup_file"
      else
        rm -f "$tmp_startup_file"
      fi
    else
      rm -f "$tmp_startup_file"
      printf 'WARNING: Could not safely remove the legacy Xedoc startup block from %s\n' \
        "$startup_file" >&2
    fi
  done
}

legacy_xedoc_pids() {
  ps -u "$(id -u)" -o pid= -o stat= -o command= | while read -r process_id process_state executable; do
    case "$process_state" in Z*) continue ;; esac
    case "$executable" in
      xedoc|xedoc\ *|xkodr|xkodr\ *|"$HOME/.xedoc/"*|"$XKODR_HOME_DIR/"*|"$HOME/Applications/Xedoc.app/"*|"/Applications/Xedoc.app/"*|"$HOME/Applications/Xkodr.app/"*|"/Applications/Xkodr.app/"*|*"$HOME/.xedoc/"*reference-router-embedder.py*|*"$HOME/.xedoc/"*remote-agent.pyz*|*"$HOME/.xedoc/"*matrix*/extensions/host_chat.py*|*"$XKODR_HOME_DIR/"*reference-router-embedder.py*|*"$XKODR_HOME_DIR/"*remote-agent.pyz*|*"$XKODR_HOME_DIR/"*matrix*/extensions/host_chat.py*)
        printf '%s\n' "$process_id"
        ;;
    esac
  done
}

stop_legacy_xedoc() {
  matrix_label="io.xedoc.matrix-host-chat"
  case "$(uname -s)" in
    Darwin)
      matrix_plist="$HOME/Library/LaunchAgents/$matrix_label.plist"
      if [ -f "$matrix_plist" ]; then
        launchctl bootout "gui/$(id -u)" "$matrix_plist" >/dev/null 2>&1 || true
        mv "$matrix_plist" "$matrix_plist.xkodr-disabled.$$" ||
          die "Could not disable the legacy Matrix LaunchAgent."
      fi
      ;;
    Linux)
      matrix_unit="$HOME/.config/systemd/user/$matrix_label.service"
      if [ -f "$matrix_unit" ]; then
        command -v systemctl >/dev/null 2>&1 ||
          die "systemctl is required to stop the legacy Matrix service."
        systemctl --user disable --now "$matrix_label.service" ||
          die "Could not stop and disable the legacy Matrix service."
        mv "$matrix_unit" "$matrix_unit.xkodr-disabled.$$" ||
          die "Could not disable the legacy Matrix service."
        systemctl --user daemon-reload || die "Could not reload user services."
      fi
      ;;
  esac
  [ -d "$HOME/.xedoc" ] || return 0
  legacy_launch_agent="$HOME/Library/LaunchAgents/com.xedoc.app-server.plist"
  legacy_app="$HOME/Applications/Xedoc.app"

  if [ "$(uname -s)" = Darwin ] && [ -f "$legacy_launch_agent" ]; then
    launchctl bootout "gui/$(id -u)" "$legacy_launch_agent" >/dev/null 2>&1 || true
  fi
  legacy_agent="$HOME/.xedoc/packages/standalone/current/bin/xedoc-remote-agentd"
  legacy_cli="$HOME/.xedoc/packages/standalone/current/bin/xedoc"
  if [ -x "$legacy_agent" ]; then
    env -u XKODR_HOME XEDOC_HOME="$HOME/.xedoc" "$legacy_agent" shutdown --xedoc-home "$HOME/.xedoc" --timeout 5 >/dev/null 2>&1 || true
  fi
  if [ -x "$legacy_cli" ]; then
    env -u XKODR_HOME XEDOC_HOME="$HOME/.xedoc" "$legacy_cli" app-server daemon stop >/dev/null 2>&1 || true
  fi
  current_agent="$XKODR_HOME_DIR/packages/standalone/current/bin/xkodr-remote-agentd"
  current_cli="$XKODR_HOME_DIR/packages/standalone/current/bin/xkodr"
  if [ -x "$current_agent" ]; then
    XKODR_HOME="$XKODR_HOME_DIR" "$current_agent" shutdown --xkodr-home "$XKODR_HOME_DIR" --timeout 5 >/dev/null 2>&1 || true
  fi
  if [ -x "$current_cli" ]; then
    XKODR_HOME="$XKODR_HOME_DIR" "$current_cli" app-server daemon stop >/dev/null 2>&1 || true
  fi
  legacy_pids="$(legacy_xedoc_pids)"
  if [ -n "$legacy_pids" ]; then
    printf '==> Stopping legacy Xedoc processes before migration\n'
    for process_id in $legacy_pids; do
      kill "$process_id" 2>/dev/null || true
    done
    attempts=0
    while [ "$attempts" -lt 10 ]; do
      legacy_pids="$(legacy_xedoc_pids)"
      [ -n "$legacy_pids" ] || break
      sleep 1
      attempts=$((attempts + 1))
    done
    if [ -n "$legacy_pids" ]; then
      printf '==> Forcing remaining legacy Xedoc processes to stop\n'
      for process_id in $legacy_pids; do
        kill -KILL "$process_id" 2>/dev/null || true
      done
      attempts=0
      while [ "$attempts" -lt 5 ]; do
        legacy_pids="$(legacy_xedoc_pids)"
        [ -n "$legacy_pids" ] || break
        sleep 1
        attempts=$((attempts + 1))
      done
    fi
    if [ -n "$legacy_pids" ]; then
      printf 'Error: legacy Xedoc processes are still running; stop them before installing.\n' >&2
      exit 1
    fi
  fi

}

uninstall_legacy_xedoc() {
  [ "$(uname -s)" = Darwin ] || return 0
  legacy_launch_agent="$HOME/Library/LaunchAgents/com.xedoc.app-server.plist"
  legacy_app="$HOME/Applications/Xedoc.app"
  if [ -f "$legacy_launch_agent" ]; then
    rm -f "$legacy_launch_agent" ||
      printf 'WARNING: Could not remove legacy LaunchAgent %s\n' "$legacy_launch_agent" >&2
  fi
  remove_legacy_startup_blocks

  for legacy_app_path in "$legacy_app" "/Applications/Xedoc.app"; do
    [ -e "$legacy_app_path" ] || continue
    rm -rf "$legacy_app_path" ||
      printf 'WARNING: Could not remove legacy Xedoc app %s\n' "$legacy_app_path" >&2
  done

  if command -v brew >/dev/null 2>&1; then
    if brew list --cask xedoc >/dev/null 2>&1; then
      brew uninstall --cask xedoc >/dev/null 2>&1 ||
        printf 'WARNING: Could not uninstall the legacy Xedoc Homebrew cask\n' >&2
    fi
    if brew tap 2>/dev/null | grep -Fx "apohl79/xedoc" >/dev/null 2>&1 &&
      ! brew list --cask xedoc >/dev/null 2>&1; then
      brew untap apohl79/xedoc >/dev/null 2>&1 ||
        printf 'WARNING: Could not remove the legacy Homebrew tap apohl79/xedoc\n' >&2
    fi
  fi
}
NON_INTERACTIVE="${XKODR_NON_INTERACTIVE:-false}"
ZSHRC_PATH="$HOME/.zshrc"
LAUNCH_AGENT_LABEL="com.xkodr.app-server"
LAUNCH_AGENT_PATH="$HOME/Library/LaunchAgents/$LAUNCH_AGENT_LABEL.plist"
SYSTEMD_USER_SERVICE_LABEL="xkodr-app-server"
SYSTEMD_USER_SERVICE_PATH="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/$SYSTEMD_USER_SERVICE_LABEL.service"
STANDALONE_ROOT="$XKODR_HOME_DIR/packages/standalone"
RELEASES_DIR="$STANDALONE_ROOT/releases"
CURRENT_LINK="$STANDALONE_ROOT/current"
EXPERIMENTAL_LINK="$STANDALONE_ROOT/experimental"
MODEL_ROUTER_RUNTIME_ROOT="$XKODR_HOME_DIR/packages/model-router-runtime"
CHECK_ONLY=false
EXPERIMENTAL=false
tmp_dir=""
app_server_was_running=false
app_server_restart_pending=false
skip_model_router_warm=false
zshrc_app_server_action="skipped"

script_dir="$(CDPATH='' cd "$(dirname "$0")" && pwd)"
repo_root="$(CDPATH='' cd "$script_dir/../.." && pwd)"

step() {
  printf '==> %s\n' "$1"
  gui_event info "$1"
}

gui_event() {
  [ "${XKODR_INSTALL_GUI:-}" = 1 ] || return 0
  printf '%s\t%s\n' "$1" "$2" >&3
}

gui_progress() {
  gui_event progress "$1"
}

die() {
  printf 'Error: %s\n' "$1" >&2
  exit 1
}

usage() {
  cat <<EOF
Usage: install.sh [--tag TAG] [--target TARGET] [--repo OWNER/REPO] [--local-zip PATH] [--experimental] [--check]

Downloads and installs the Xkodr binary release for the current release tag,
or installs a local release ZIP without contacting GitHub. The legacy xedoc
command remains available.

Options:
  --tag TAG        Release tag to install. Defaults to the current vX.Y.Z tag.
  --target TARGET  Release target triple. Defaults to the current platform.
  --repo OWNER/REPO
                   GitHub repository to read releases from. Defaults to apohl79/xkodr.
  --local-zip PATH  Install a local release ZIP instead of downloading one from GitHub.
                   The ZIP must contain xkodr-package.json.
  --experimental    Install a local ZIP as xkodr-experimental and xedoc-experimental.
                   This option requires --local-zip.
  --check          Verify that the release asset exists, then print the plan and exit.
  -h, --help       Show this help.

Environment:
  XKODR_RELEASE_TAG     Same as --tag.
  XKODR_RELEASE_TARGET  Same as --target.
  XKODR_RELEASE_REPO    Same as --repo.
  XKODR_LOCAL_ZIP       Same as --local-zip.
  XKODR_INSTALL_DIR     Directory for the visible xkodr/xedoc symlinks. Defaults to ~/.local/bin.
  XKODR_HOME            Xkodr home directory; takes precedence over XEDOC_HOME.
  XEDOC_HOME            Legacy home override. Defaults to ~/.xkodr and migrates an existing ~/.xedoc.
  XKODR_NON_INTERACTIVE  Set to 1, true, or yes to skip prompts.
  GH_TOKEN/GITHUB_TOKEN Optional GitHub token for API requests.
EOF
}

parse_args() {
  while [ "$#" -gt 0 ]; do
    case "$1" in
      --tag)
        [ "$#" -ge 2 ] || die "--tag requires a value."
        RELEASE_TAG="$2"
        shift
        ;;
      --target)
        [ "$#" -ge 2 ] || die "--target requires a value."
        RELEASE_TARGET="$2"
        shift
        ;;
      --repo)
        [ "$#" -ge 2 ] || die "--repo requires a value."
        RELEASE_REPO="$2"
        shift
        ;;
      --local-zip)
        [ "$#" -ge 2 ] || die "--local-zip requires a value."
        LOCAL_ZIP="$2"
        shift
        ;;
      --experimental)
        EXPERIMENTAL=true
        ;;
      --check)
        CHECK_ONLY=true
        ;;
      -h | --help)
        usage
        exit 0
        ;;
      *)
        die "Unknown argument: $1"
        ;;
    esac
    shift
  done
}

parse_args "$@"

require_command() {
  command -v "$1" >/dev/null 2>&1 || die "$1 is required."
}

prompt_user_available() {
  case "$NON_INTERACTIVE" in
    1 | [Tt][Rr][Uu][Ee] | [Yy][Ee][Ss])
      return 1
      ;;
  esac

  if ( : </dev/tty ) 2>/dev/null || [ -t 0 ]; then
    return 0
  fi

  return 1
}

prompt_yes_no() {
  prompt="$1"
  if ! prompt_user_available; then
    return 1
  fi

  gui_event prompt "$prompt"
  printf '%s [y/N] ' "$prompt" >/dev/tty 2>/dev/null ||
    printf '%s [y/N] ' "$prompt"
  if ( : </dev/tty ) 2>/dev/null; then
    IFS= read -r answer </dev/tty || return 1
  else
    IFS= read -r answer || return 1
  fi

  gui_event prompt ""
  case "$answer" in
    y | Y | yes | YES)
      return 0
      ;;
    *)
      return 1
      ;;
  esac
}

app_server_is_running() {
  [ -x "$XKODR_BIN_PATH" ] &&
    "$XKODR_BIN_PATH" app-server daemon version >/dev/null 2>&1
}

restart_running_app_server() {
  if [ "$app_server_was_running" != true ]; then
    return 0
  fi

  if ! prompt_user_available; then
    step "App-server was running before the upgrade; leaving it running in non-interactive mode"
    return
  fi

  if ! prompt_yes_no "The Xkodr app-server is running. Restart it to use the upgraded version?"; then
    step "Leaving the running Xkodr app-server unchanged"
    return
  fi

  if [ "$zshrc_app_server_action" = "launchagent" ]; then
    app_server_restart_pending=true
    return
  fi

  step "Restarting Xkodr app-server"
  if [ "$zshrc_app_server_action" = "systemd" ]; then
    if systemctl --user restart "$SYSTEMD_USER_SERVICE_LABEL.service"; then
      step "Xkodr app-server restarted"
    else
      printf 'WARNING: Could not restart the Xkodr app-server systemd user service. Run: systemctl --user restart %s.service\n' \
        "$SYSTEMD_USER_SERVICE_LABEL" >&2
    fi
    return
  fi
  if "$XKODR_BIN_PATH" app-server daemon restart >/dev/null 2>&1; then
    step "Xkodr app-server restarted"
  else
    printf 'WARNING: Could not restart the running Xkodr app-server. Run: "%s" app-server daemon restart\n' \
      "$XKODR_BIN_PATH" >&2
  fi
}

# macOS Local Network privacy judges the program at the root of a process
# chain. Restarts run by this installer (or by remote-agent-configure) leave the
# app-server and remote-agent broker under the installer's chain, which may be
# denied LAN multicast, so the final restart goes through the LaunchAgent.
restart_app_server_through_launch_agent() {
  if [ "$zshrc_app_server_action" != "launchagent" ] ||
    [ "$app_server_restart_pending" != true ]; then
    return 0
  fi

  step "Restarting Xkodr app-server through its LaunchAgent"
  restarted=false
  if "$XKODR_BIN_PATH" app-server daemon stop >/dev/null 2>&1 &&
    launchctl kickstart -k "gui/$(id -u)/$LAUNCH_AGENT_LABEL" >/dev/null 2>&1; then
    attempts=0
    until app_server_is_running || [ "$attempts" -ge 60 ]; do
      attempts=$((attempts + 1))
      sleep 1
    done
    if app_server_is_running; then
      restarted=true
    fi
  fi
  if [ "$restarted" = true ]; then
    step "Xkodr app-server restarted"
    return 0
  fi

  if ! app_server_is_running; then
    "$XKODR_BIN_PATH" app-server daemon start >/dev/null 2>&1 || true
  fi
  printf 'WARNING: Could not restart the Xkodr app-server through its LaunchAgent; LAN host discovery may fail until you run: launchctl kickstart -k gui/%s/%s\n' \
    "$(id -u)" "$LAUNCH_AGENT_LABEL" >&2
}

# The bridge connector runs as its own service from the managed binary, so an
# upgrade leaves it on the old version until it is restarted.
restart_bridge_connectors() {
  [ "$EXPERIMENTAL" = false ] || return 0
  case "$(uname -s)" in
    Darwin)
      for plist in "$HOME"/Library/LaunchAgents/com.xkodr.bridge-connector-*.plist; do
        [ -f "$plist" ] || continue
        label="$(basename "$plist" .plist)"
        step "Restarting bridge connector $label"
        launchctl kickstart -k "gui/$(id -u)/$label" >/dev/null 2>&1 ||
          printf 'WARNING: Could not restart the bridge connector. Run: launchctl kickstart -k gui/%s/%s\n' \
            "$(id -u)" "$label" >&2
      done
      ;;
    Linux)
      command -v systemctl >/dev/null 2>&1 || return 0
      for unit in "$HOME"/.config/systemd/user/com.xkodr.bridge-connector-*.service; do
        [ -f "$unit" ] || continue
        label="$(basename "$unit")"
        step "Restarting bridge connector $label"
        systemctl --user restart "$label" ||
          printf 'WARNING: Could not restart the bridge connector. Run: systemctl --user restart %s\n' \
            "$label" >&2
      done
      ;;
  esac
}

# The broker controller and router model can stay unchanged across releases.
# Use the PID only to inspect the command, never to signal a process.
service_pid() {
  [ -f "$1" ] || return 0
  sed -n 's/.*"pid"[[:space:]]*:[[:space:]]*\([0-9][0-9]*\).*/\1/p' "$1" | head -n 1
}

service_uses_release() (
  command_line="$(ps -ww -p "$1" -o command= 2>/dev/null)" || return 1
  resources="$(CDPATH='' cd "$2" && pwd -P)/xkodr-resources"
  case "$command_line" in
    *" $resources/$3 "*|*" $2/xkodr-resources/$3 "*) return 0 ;;
    *) return 1 ;;
  esac
)

configure_first_run_host_gui() {
  [ "$EXPERIMENTAL" = false ] || return 0

  bootstrap_config="$XKODR_HOME_DIR/remote-agent/bootstrap.toml"
  if [ ! -f "$bootstrap_config" ]; then
    if prompt_user_available; then
      step "Running first-time remote-agent setup"
      "$CURRENT_LINK/bin/xkodr-session" remote-agent-configure ||
        die "First-time remote-agent setup failed."
    else
      step "Setting up local Host GUI access without prompts; run xkodr-session remote-agent-configure to enable remote sessions"
    fi
    if [ ! -f "$bootstrap_config" ]; then
      mkdir -p "$XKODR_HOME_DIR/remote-agent" &&
        chmod 700 "$XKODR_HOME_DIR/remote-agent" &&
        (
          umask 077
          printf 'controller = "unix://%s/app-server-control/app-server-control.sock"\n' \
            "$XKODR_HOME_DIR" >"$bootstrap_config"
        ) || die "Could not write the remote-agent bootstrap."
    fi
  fi

  # The broker rejects a bootstrap that is readable by group or others.
  /bin/chmod 600 "$bootstrap_config" || die "Could not secure the remote-agent bootstrap."

  "$XKODR_BIN_PATH" app-server daemon start >/dev/null 2>&1 || true
  set -- ensure --xkodr-home "$XKODR_HOME_DIR" --initialize-empty-config-if-fresh
  broker_pid="$(service_pid "$XKODR_HOME_DIR/remote-agent/broker.pid")"
  if [ -n "$broker_pid" ] &&
    ! service_uses_release "$broker_pid" "$release_dir" "remote-agent/remote-agent.pyz"; then
    step "Restarting the Host GUI broker from the installed release"
    set -- "$@" --restart
  fi
  XKODR_REMOTE_AGENT_BOOTSTRAP="$bootstrap_config" \
    "$CURRENT_LINK/bin/xkodr-remote-agentd" "$@" >/dev/null ||
    printf 'WARNING: Could not start the installed Host GUI broker. Run: xkodr-remote-agentd ensure --restart --initialize-empty-config-if-fresh\n' >&2

  if [ "$zshrc_app_server_action" = "launchagent" ]; then
    app_server_restart_pending=true
  fi
}

# Graceful restarts cannot replace a hung service, so stop it with TERM and then KILL.
stop_process_hard() {
  [ -n "$1" ] && kill -0 "$1" 2>/dev/null || return 0
  kill "$1" 2>/dev/null || true
  attempts=0
  while kill -0 "$1" 2>/dev/null && [ "$attempts" -lt 10 ]; do
    attempts=$((attempts + 1))
    sleep 1
  done
  if kill -0 "$1" 2>/dev/null; then
    kill -KILL "$1" 2>/dev/null || true
    sleep 1
  fi
  ! kill -0 "$1" 2>/dev/null
}

app_server_uses_release() {
  command_line="$(ps -ww -p "$1" -o command= 2>/dev/null)" || return 1
  resources="$(CDPATH='' cd "$release_dir" && pwd -P)"
  case "$command_line" in
    "$resources/bin/xkodr app-server"* | "$release_dir/bin/xkodr app-server"* | "$CURRENT_LINK/bin/xkodr app-server"*) return 0 ;;
    *) return 1 ;;
  esac
}

# Runs last: whatever the earlier restart steps did (or skipped, or failed
# silently), the Host GUI broker and app-server must end on the new release.
ensure_latest_services_running() {
  [ "$EXPERIMENTAL" = false ] || return 0

  broker_pid="$(service_pid "$XKODR_HOME_DIR/remote-agent/broker.pid")"
  if [ -n "$broker_pid" ] && kill -0 "$broker_pid" 2>/dev/null &&
    ! service_uses_release "$broker_pid" "$release_dir" "remote-agent/remote-agent.pyz"; then
    step "Stopping the outdated Host GUI broker (pid $broker_pid)"
    stop_process_hard "$broker_pid" || die "Could not stop the outdated Host GUI broker (pid $broker_pid)."
    XKODR_REMOTE_AGENT_BOOTSTRAP="$XKODR_HOME_DIR/remote-agent/bootstrap.toml" \
      "$CURRENT_LINK/bin/xkodr-remote-agentd" ensure --xkodr-home "$XKODR_HOME_DIR" \
      --initialize-empty-config-if-fresh >/dev/null ||
      die "Could not start the installed Host GUI broker."
    broker_pid="$(service_pid "$XKODR_HOME_DIR/remote-agent/broker.pid")"
    if [ -z "$broker_pid" ] ||
      ! service_uses_release "$broker_pid" "$release_dir" "remote-agent/remote-agent.pyz"; then
      die "The Host GUI broker is not running from the installed release."
    fi
    step "Host GUI broker restarted (pid $broker_pid)"
  fi

  server_pid="$(service_pid "$XKODR_HOME_DIR/app-server-daemon/app-server.pid")"
  if [ -n "$server_pid" ] && kill -0 "$server_pid" 2>/dev/null &&
    ! app_server_uses_release "$server_pid"; then
    step "Stopping the outdated Xkodr app-server (pid $server_pid)"
    "$XKODR_BIN_PATH" app-server daemon stop >/dev/null 2>&1 || true
    stop_process_hard "$server_pid" || die "Could not stop the outdated Xkodr app-server (pid $server_pid)."
    if [ "$zshrc_app_server_action" = "launchagent" ]; then
      launchctl kickstart -k "gui/$(id -u)/$LAUNCH_AGENT_LABEL" >/dev/null 2>&1 || true
    fi
    attempts=0
    until app_server_is_running || [ "$attempts" -ge 30 ]; do
      [ "$attempts" -ne 5 ] || "$XKODR_BIN_PATH" app-server daemon start >/dev/null 2>&1 || true
      attempts=$((attempts + 1))
      sleep 1
    done
    server_pid="$(service_pid "$XKODR_HOME_DIR/app-server-daemon/app-server.pid")"
    if [ -z "$server_pid" ] || ! app_server_uses_release "$server_pid"; then
      die "The Xkodr app-server is not running from the installed release."
    fi
    step "Xkodr app-server restarted (pid $server_pid)"
  fi
}

restart_model_router_daemon() {
  runtime_dir="$1/xkodr-resources/model-router/runtime"
  runtime_real_dir="$(CDPATH='' cd "$runtime_dir" && pwd -P)"
  runtime_state_dir="$(dirname "$runtime_real_dir")"
  state_path="$runtime_state_dir/embedder-daemon.json"
  legacy_state_path="$CURRENT_LINK/xkodr-resources/model-router/runtime/embedder-daemon.json"
  if [ ! -f "$state_path" ] && [ -f "$legacy_state_path" ]; then
    state_path="$legacy_state_path"
  fi
  embedder="$1/xkodr-resources/model-router/reference-router-embedder.py"
  python="$(runtime_python "$1" "$runtime_dir")"

  router_pid="$(service_pid "$state_path")"
  if [ -z "$router_pid" ] || ! kill -0 "$router_pid" 2>/dev/null; then
    [ -f "$state_path" ] && rm -f "$state_path"
    return 0
  fi
  if [ "$state_path" != "$legacy_state_path" ] &&
    service_uses_release "$router_pid" "$1" "model-router/reference-router-embedder.py"; then
    return 0
  fi

  step "Gracefully restarting model-router semantic runtime"
  # Older embedders can exit before sending the shutdown acknowledgement.
  if ! "$python" -B "$embedder" "$runtime_dir" --stop-daemon "$state_path" 2>/dev/null; then
    sleep 1
    if kill -0 "$router_pid" 2>/dev/null; then
      printf 'WARNING: Could not stop the running model-router semantic runtime. Leaving it unchanged.\n' >&2
      skip_model_router_warm=true
    fi
  fi
}

rewrite_zshrc_app_server_block() {
  zshrc_begin_marker="# >>> Xkodr app-server installer >>>"
  zshrc_end_marker="# <<< Xkodr app-server installer <<<"
  zshrc_start_line="  \"$XKODR_BIN_PATH\" app-server daemon start >/dev/null 2>&1 &!"
  tmp_profile="$tmp_dir/zshrc.$$.tmp"

  awk \
    -v begin="$zshrc_begin_marker" \
    -v end="$zshrc_end_marker" \
    -v bin="$XKODR_BIN_PATH" \
    -v start_line="$zshrc_start_line" '
      BEGIN {
        in_block = 0
        replaced = 0
      }
      $0 == begin {
        if (!replaced) {
          print begin
          print "if [ -x \"" bin "\" ]; then"
          print start_line
          print "fi"
          print end
          replaced = 1
        }
        in_block = 1
        next
      }
      in_block {
        if ($0 == end) {
          in_block = 0
        }
        next
      }
      {
        print
      }
      END {
        if (in_block != 0) {
          exit 1
        }
      }
    ' "$ZSHRC_PATH" >"$tmp_profile"
  mv "$tmp_profile" "$ZSHRC_PATH"
}

append_zshrc_app_server_block() {
  zshrc_begin_marker="# >>> Xkodr app-server installer >>>"
  zshrc_end_marker="# <<< Xkodr app-server installer <<<"

  {
    printf '\n%s\n' "$zshrc_begin_marker"
    printf 'if [ -x "%s" ]; then\n' "$XKODR_BIN_PATH"
    printf '  "%s" app-server daemon start >/dev/null 2>&1 &!\n' "$XKODR_BIN_PATH"
    printf 'fi\n%s\n' "$zshrc_end_marker"
  } >>"$ZSHRC_PATH"
}

write_launch_agent() {
  mkdir -p "$(dirname "$LAUNCH_AGENT_PATH")"
  launch_agent_binary_path="$(
    printf '%s\n' "$XKODR_BIN_PATH" |
      sed -e 's/&/\&amp;/g' -e 's/</\&lt;/g' -e 's/>/\&gt;/g' -e 's/"/\&quot;/g' -e "s/'/\&apos;/g"
  )"
  # macOS Local Network privacy judges the LaunchAgent program. Starting through
  # Apple's /bin/sh keeps LAN discovery multicast working for the app-server
  # and remote-agent broker it spawns; launching xkodr directly is denied.
  cat >"$LAUNCH_AGENT_PATH" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>$LAUNCH_AGENT_LABEL</string>
  <key>ProgramArguments</key>
  <array>
    <string>/bin/sh</string>
    <string>-c</string>
    <string>"\$0" app-server daemon start; exit \$?</string>
    <string>$launch_agent_binary_path</string>
  </array>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <false/>
</dict>
</plist>
EOF
  launchctl bootout "gui/$(id -u)" "$LAUNCH_AGENT_PATH" >/dev/null 2>&1 || true
  launchctl bootstrap "gui/$(id -u)" "$LAUNCH_AGENT_PATH" >/dev/null 2>&1 ||
  printf 'WARNING: Could not load the Xkodr app-server LaunchAgent. Load it with: launchctl bootstrap gui/$(id -u) "%s"\n' "$LAUNCH_AGENT_PATH" >&2
}

write_systemd_user_service() {
  mkdir -p "$(dirname "$SYSTEMD_USER_SERVICE_PATH")"
  systemd_binary_path="$(
    printf '%s\n' "$XKODR_BIN_PATH" |
      sed -e 's/\\/\\\\/g' -e 's/"/\\"/g' -e 's/ /\\x20/g' -e 's/\$/$$/g' -e 's/%/%%/g'
  )"
  cat >"$SYSTEMD_USER_SERVICE_PATH" <<EOF
[Unit]
Description=Xkodr app-server
After=default.target

[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart="$systemd_binary_path" app-server daemon start
ExecStop="$systemd_binary_path" app-server daemon stop
TimeoutStartSec=90
TimeoutStopSec=30

[Install]
WantedBy=default.target
EOF
  if systemctl --user daemon-reload &&
    systemctl --user enable --now "$SYSTEMD_USER_SERVICE_LABEL.service"; then
    zshrc_app_server_action="systemd"
  else
    printf 'WARNING: Wrote %s but could not enable it. Run: systemctl --user enable --now %s.service\n' \
      "$SYSTEMD_USER_SERVICE_PATH" "$SYSTEMD_USER_SERVICE_LABEL" >&2
    zshrc_app_server_action="systemd"
  fi
}

configure_app_server_startup() {
  zshrc_app_server_action="skipped"
  choice=""

  zshrc_begin_marker="# >>> Xkodr app-server installer >>>"
  zshrc_end_marker="# <<< Xkodr app-server installer <<<"
  if [ -f "$LAUNCH_AGENT_PATH" ]; then
    choice="launchagent"
  elif [ "$(uname -s)" = "Linux" ] &&
    [ -f "$SYSTEMD_USER_SERVICE_PATH" ] &&
    command -v systemctl >/dev/null 2>&1 &&
    systemctl --user show-environment >/dev/null 2>&1; then
    choice="systemd"
  elif [ -f "$ZSHRC_PATH" ] &&
    grep -F "$zshrc_begin_marker" "$ZSHRC_PATH" >/dev/null 2>&1 &&
    grep -F "$zshrc_end_marker" "$ZSHRC_PATH" >/dev/null 2>&1; then
    choice="zshrc"
  fi

  if [ -z "$choice" ]; then
    if ! prompt_user_available; then
      return
    fi
    if [ "${XKODR_INSTALL_GUI:-}" = 1 ]; then
      if [ "$(uname -s)" = Darwin ] &&
        prompt_yes_no "Start Xkodr app-server automatically with a LaunchAgent?"; then
        choice="launchagent"
      elif [ "$(uname -s)" = Linux ] &&
        command -v systemctl >/dev/null 2>&1 &&
        systemctl --user show-environment >/dev/null 2>&1 &&
        prompt_yes_no "Start Xkodr app-server automatically with a systemd user service?"; then
        choice="systemd"
      elif prompt_yes_no "Start Xkodr app-server from .zshrc?"; then
        choice="zshrc"
      else
        choice="none"
      fi
    fi
    while [ -z "$choice" ]; do
      if [ "$(uname -s)" = "Darwin" ]; then
        prompt='Choose Xkodr app-server auto-start: [l]aunchagent, [z]shrc, [n]one: '
      elif command -v systemctl >/dev/null 2>&1 &&
        systemctl --user show-environment >/dev/null 2>&1; then
        prompt='Choose Xkodr app-server auto-start: [s]ystemd, [z]shrc, [n]one: '
      else
        prompt='Choose Xkodr app-server auto-start: [z]shrc, [n]one: '
      fi
      printf '%s' "$prompt" >/dev/tty 2>/dev/null || printf '%s' "$prompt"
      if ( : </dev/tty ) 2>/dev/null; then
        IFS= read -r answer </dev/tty || return
      else
        IFS= read -r answer || return
      fi
      case "$answer" in
        s | S | systemd | Systemd)
          if [ "$(uname -s)" = Linux ] &&
            command -v systemctl >/dev/null 2>&1 &&
            systemctl --user show-environment >/dev/null 2>&1; then
            choice="systemd"
          else
            printf 'A systemd user session is not available. Enter z or n.\n' >/dev/tty 2>/dev/null ||
              printf 'A systemd user session is not available. Enter z or n.\n'
          fi
          ;;
        l | L | launchagent | LaunchAgent)
          if [ "$(uname -s)" = "Darwin" ]; then
            choice="launchagent"
          else
            printf 'LaunchAgents are only available on macOS. Enter z or n.\n' >/dev/tty 2>/dev/null ||
              printf 'LaunchAgents are only available on macOS. Enter z or n.\n'
          fi
          ;;
        z | Z | zshrc | ZSHRC) choice="zshrc" ;;
        n | N | none | NONE) choice="none" ;;
        *)
          if [ "$(uname -s)" = "Darwin" ]; then
            printf 'Enter l, z, or n.\n' >/dev/tty 2>/dev/null || printf 'Enter l, z, or n.\n'
          elif command -v systemctl >/dev/null 2>&1 &&
            systemctl --user show-environment >/dev/null 2>&1; then
            printf 'Enter s, z, or n.\n' >/dev/tty 2>/dev/null || printf 'Enter s, z, or n.\n'
          else
            printf 'Enter z or n.\n' >/dev/tty 2>/dev/null || printf 'Enter z or n.\n'
          fi
          ;;
      esac
    done
  fi

  if [ "$choice" = "launchagent" ]; then
    if [ "$(uname -s)" != "Darwin" ]; then
      step "LaunchAgents are only available on macOS; app-server auto-start was not configured"
      return
    fi
    write_launch_agent
    zshrc_app_server_action="launchagent"
    return
  fi
  if [ "$choice" = "systemd" ]; then
    write_systemd_user_service
    return
  fi
  if [ "$choice" != "zshrc" ]; then
    zshrc_app_server_action="disabled"
    return
  fi

  zshrc_start_line="  \"$XKODR_BIN_PATH\" app-server daemon start >/dev/null 2>&1 &!"
  if [ -f "$ZSHRC_PATH" ] &&
    grep -F "$zshrc_begin_marker" "$ZSHRC_PATH" >/dev/null 2>&1 &&
    grep -F "$zshrc_end_marker" "$ZSHRC_PATH" >/dev/null 2>&1 &&
    grep -F "$zshrc_start_line" "$ZSHRC_PATH" >/dev/null 2>&1; then
    zshrc_app_server_action="configured"
    return
  fi

  if [ -f "$ZSHRC_PATH" ] &&
    grep -F "$zshrc_begin_marker" "$ZSHRC_PATH" >/dev/null 2>&1; then
    rewrite_zshrc_app_server_block
    zshrc_app_server_action="updated"
    return
  fi

  append_zshrc_app_server_block
  zshrc_app_server_action="added"
}

github_token() {
  if [ -n "${GH_TOKEN:-}" ]; then
    printf '%s\n' "$GH_TOKEN"
    return
  fi
  if [ -n "${GITHUB_TOKEN:-}" ]; then
    printf '%s\n' "$GITHUB_TOKEN"
  fi
  return 0
}

download_file() {
  url="$1"
  output="$2"
  token="$(github_token)"

  if command -v curl >/dev/null 2>&1; then
    if [ -n "$token" ]; then
      curl -fL --progress-bar \
        -H "Accept: application/octet-stream" \
        -H "Authorization: Bearer $token" \
        "$url" \
        -o "$output"
    else
      curl -fL --progress-bar \
        -H "Accept: application/octet-stream" \
        "$url" \
        -o "$output"
    fi
    return
  fi

  if command -v wget >/dev/null 2>&1; then
    if [ -n "$token" ]; then
      wget -q \
        --header="Accept: application/octet-stream" \
        --header="Authorization: Bearer $token" \
        -O "$output" \
        "$url"
    else
      wget -q \
        --header="Accept: application/octet-stream" \
        -O "$output" \
        "$url"
    fi
    return
  fi

  die "curl or wget is required."
}

download_text() {
  url="$1"
  token="$(github_token)"

  if command -v curl >/dev/null 2>&1; then
    if [ -n "$token" ]; then
      curl -fsSL -H "Authorization: Bearer $token" "$url"
    else
      curl -fsSL "$url"
    fi
    return
  fi

  if command -v wget >/dev/null 2>&1; then
    if [ -n "$token" ]; then
      wget -q --header="Authorization: Bearer $token" -O - "$url"
    else
      wget -q -O - "$url"
    fi
    return
  fi

  die "curl or wget is required."
}

validate_repo() {
  printf '%s\n' "$1" | grep -Eq '^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$' ||
    die "Invalid GitHub repository: $1"
}

validate_tag() {
  printf '%s\n' "$1" |
    grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+(-(alpha|beta)(\.[0-9]+)?)?$' ||
    die "Invalid Xkodr release tag: $1"
}

validate_target() {
  case "$1" in
    aarch64-apple-darwin | x86_64-apple-darwin | aarch64-unknown-linux-gnu | x86_64-unknown-linux-gnu)
      ;;
    *)
      die "Unsupported target: $1"
      ;;
  esac
}

read_workspace_version() {
  cargo_toml="$repo_root/xkodr-rs/Cargo.toml"
  [ -f "$cargo_toml" ] || return 1

  awk '
    $0 == "[workspace.package]" {
      in_workspace_package = 1
      next
    }
    in_workspace_package && /^\[/ {
      exit
    }
    in_workspace_package && /^[[:space:]]*version[[:space:]]*=/ {
      version = $0
      sub(/^[^"]*"/, "", version)
      sub(/".*$/, "", version)
      print version
      exit
    }
  ' "$cargo_toml"
}

current_release_tag() {
  if [ -n "$RELEASE_TAG" ]; then
    validate_tag "$RELEASE_TAG"
    printf '%s\n' "$RELEASE_TAG"
    return
  fi

  tag=""
  if command -v git >/dev/null 2>&1 && [ -d "$repo_root/.git" ]; then
    tag="$(
      git -C "$repo_root" tag --points-at HEAD 2>/dev/null |
        grep -E '^v[0-9]+\.[0-9]+\.[0-9]+' |
        tail -n 1 || true
    )"
  fi

  if [ -z "$tag" ]; then
    version="$(read_workspace_version || true)"
    if [ -n "$version" ]; then
      tag="v$version"
    else
      tag="$(latest_release_tag)"
    fi
  fi

  validate_tag "$tag"
  printf '%s\n' "$tag"
}

detect_target() {
  if [ -n "$RELEASE_TARGET" ]; then
    validate_target "$RELEASE_TARGET"
    printf '%s\n' "$RELEASE_TARGET"
    return
  fi

  case "$(uname -s)" in
    Darwin)
      os="darwin"
      ;;
    Linux)
      os="linux"
      ;;
    *)
      die "Only macOS and Linux are supported by this installer. On Windows, run in PowerShell: irm https://raw.githubusercontent.com/apohl79/xkodr/main/scripts/install/install.ps1 | iex"
      ;;
  esac

  case "$(uname -m)" in
    arm64 | aarch64)
      arch="aarch64"
      ;;
    x86_64 | amd64)
      arch="x86_64"
      ;;
    *)
      die "Unsupported architecture: $(uname -m)"
      ;;
  esac

  if [ "$os" = "darwin" ] && [ "$arch" = "x86_64" ]; then
    if [ "$(sysctl -n sysctl.proc_translated 2>/dev/null || true)" = "1" ]; then
      arch="aarch64"
    fi
  fi

  if [ "$os" = "darwin" ]; then
    printf '%s-apple-darwin\n' "$arch"
  elif [ "$arch" = "aarch64" ]; then
    printf 'aarch64-unknown-linux-gnu\n'
  else
    printf 'x86_64-unknown-linux-gnu\n'
  fi
}

release_metadata_url() {
  tag="$1"
  printf 'https://api.github.com/repos/%s/releases/tags/%s\n' "$RELEASE_REPO" "$tag"
}

latest_release_metadata_url() {
  printf 'https://api.github.com/repos/%s/releases/latest\n' "$RELEASE_REPO"
}

latest_release_tag() {
  if ! release_json="$(download_text "$(latest_release_metadata_url)")"; then
    die "Could not fetch the latest Xkodr release metadata. GitHub API may be unavailable or rate limited."
  fi

  tag="$(printf '%s\n' "$release_json" | sed -n 's/.*"tag_name":[[:space:]]*"\([^"]*\)".*/\1/p' | head -n 1)"
  [ -n "$tag" ] || die "Could not resolve the latest Xkodr release tag."
  validate_tag "$tag"
  printf '%s\n' "$tag"
}

local_package_metadata_field() {
  field="$1"
  printf '%s\n' "$local_package_metadata" |
    sed -n "s/.*\"$field\":[[:space:]]*\"\([^\"]*\)\".*/\1/p" |
    head -n 1
}

local_runtime_archive() {
  asset="$1"
  local_zip_dir="$(dirname "$LOCAL_ZIP")"
  sibling_archive="$local_zip_dir/$asset"
  if [ -f "$sibling_archive" ]; then
    printf '%s\n' "$sibling_archive"
    return
  fi

  runtime_archive="$(
    find "$local_zip_dir/../model-router-runtime" \
      -type f \
      -name "$asset" \
      -print \
      -quit 2>/dev/null
  )"
  if [ -n "$runtime_archive" ]; then
    printf '%s\n' "$runtime_archive"
    return
  fi

  printf '%s\n' "$sibling_archive"
}

prepare_local_package() {
  [ -n "$LOCAL_ZIP" ] || return 1
  [ -f "$LOCAL_ZIP" ] || die "Local package ZIP does not exist: $LOCAL_ZIP"
  case "$LOCAL_ZIP" in
    *.zip) ;;
    *) die "Local package must be a ZIP file: $LOCAL_ZIP" ;;
  esac

  LOCAL_ZIP="$(CDPATH='' cd "$(dirname "$LOCAL_ZIP")" && pwd)/$(basename "$LOCAL_ZIP")"
  local_package_metadata="$(unzip -p "$LOCAL_ZIP" xkodr-package.json 2>/dev/null || true)"
  [ -n "$local_package_metadata" ] ||
    die "Local package ZIP is missing xkodr-package.json: $LOCAL_ZIP"

  local_version="$(local_package_metadata_field version)"
  local_target="$(local_package_metadata_field target)"
  [ -n "$local_version" ] ||
    die "Local package metadata is missing version: $LOCAL_ZIP"
  [ -n "$local_target" ] ||
    die "Local package metadata is missing target: $LOCAL_ZIP"

  local_tag="v$local_version"
  validate_tag "$local_tag"
  if [ -n "$RELEASE_TAG" ]; then
    validate_tag "$RELEASE_TAG"
    [ "$RELEASE_TAG" = "$local_tag" ] ||
      die "Local package version does not match tag $RELEASE_TAG."
  else
    RELEASE_TAG="$local_tag"
  fi

  validate_target "$local_target"
  if [ -n "$RELEASE_TARGET" ]; then
    validate_target "$RELEASE_TARGET"
    [ "$RELEASE_TARGET" = "$local_target" ] ||
      die "Local package target does not match target $RELEASE_TARGET."
  else
    RELEASE_TARGET="$local_target"
  fi
}

release_url_for_asset() {
  tag="$1"
  asset="$2"
  release_json="$(download_text "$(release_metadata_url "$tag")")"

  asset_url="$(printf '%s\n' "$release_json" | awk -v asset="$asset" '
    /"url":[[:space:]]*"[^"]+"/ {
      candidate_url = $0
      sub(/^.*"url":[[:space:]]*"/, "", candidate_url)
      sub(/".*$/, "", candidate_url)
    }

    /"name":[[:space:]]*"[^"]+"/ {
      name = $0
      sub(/^.*"name":[[:space:]]*"/, "", name)
      sub(/".*$/, "", name)
      if (name == asset) {
        url = candidate_url
      }
    }

    END {
      if (url != "") {
        print url
      }
    }
  ')"

  asset_api_prefix="https://api.github.com/repos/$RELEASE_REPO/releases/assets/"
  case "$asset_url" in
    "$asset_api_prefix"*) ;;
    *) die "Could not find release asset $asset for tag $tag in $RELEASE_REPO." ;;
  esac
  asset_id="${asset_url#"$asset_api_prefix"}"
  case "$asset_id" in
    "" | *[!0-9]*)
      die "Could not find release asset $asset for tag $tag in $RELEASE_REPO."
      ;;
  esac
  printf '%s\n' "$asset_url"
}

release_asset_digest() {
  tag="$1"
  asset="$2"
  release_json="$(download_text "$(release_metadata_url "$tag")")"

  digest="$(printf '%s\n' "$release_json" | awk -v asset="$asset" '
    /"name":[[:space:]]*"[^"]+"/ {
      name = $0
      sub(/^.*"name":[[:space:]]*"/, "", name)
      sub(/".*$/, "", name)
      if (name == asset) {
        in_asset = 1
        asset_depth = depth
      }
    }

    in_asset && /"digest":[[:space:]]*"[^"]+"/ {
      digest = $0
      sub(/^.*"digest":[[:space:]]*"/, "", digest)
      sub(/".*$/, "", digest)
    }

    {
      line = $0
      opens = gsub(/\{/, "{", line)
      closes = gsub(/\}/, "}", line)
      depth += opens - closes

      if (in_asset && depth < asset_depth) {
        in_asset = 0
      }
    }

    END {
      if (digest != "") {
        print digest
      }
    }
  ')"

  case "$digest" in
    sha256:????????????????????????????????????????????????????????????????)
      printf '%s\n' "${digest#sha256:}"
      ;;
    *)
      die "Could not find release asset $asset for tag $tag in $RELEASE_REPO."
      ;;
  esac
}

file_sha256() {
  path="$1"

  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$path" | awk '{print $1}'
    return
  fi

  if command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$path" | awk '{print $1}'
    return
  fi

  if command -v openssl >/dev/null 2>&1; then
    openssl dgst -sha256 "$path" | sed 's/^.*= //'
    return
  fi

  die "sha256sum, shasum, or openssl is required to verify the download."
}

verify_archive_digest() {
  archive_path="$1"
  expected_digest="$2"
  actual_digest="$(file_sha256 "$archive_path")"

  if [ "$actual_digest" != "$expected_digest" ]; then
    printf 'Expected: %s\n' "$expected_digest" >&2
    printf 'Actual:   %s\n' "$actual_digest" >&2
    die "Downloaded archive checksum did not match."
  fi
}

replace_path_with_symlink() {
  link_path="$1"
  link_target="$2"
  tmp_link="$3"

  rm -f "$tmp_link"
  ln -s "$link_target" "$tmp_link"

  if mv -Tf "$tmp_link" "$link_path" 2>/dev/null; then
    return
  fi

  if mv -hf "$tmp_link" "$link_path" 2>/dev/null; then
    return
  fi

  rm -f "$link_path"
  mv -f "$tmp_link" "$link_path"
}

release_dir_is_complete() {
  release_dir="$1"
  expected_name="$2"

  [ -d "$release_dir" ] &&
    [ "$(basename "$release_dir")" = "$expected_name" ] &&
    [ -f "$release_dir/xkodr-package.json" ] &&
    [ -x "$release_dir/bin/xkodr" ] &&
    [ -L "$release_dir/bin/xedoc" ] &&
    [ -x "$release_dir/bin/xkodr-session" ] &&
    [ -x "$release_dir/xkodr-path/rg" ]
}

install_zip_release() {
  release_dir="$1"
  archive_path="$2"
  stage_release="$RELEASES_DIR/.staging.$(basename "$release_dir").$$"

  mkdir -p "$RELEASES_DIR"
  rm -rf "$stage_release"
  mkdir -p "$stage_release"
  unzip -q "$archive_path" -d "$stage_release"
  if [ -d "$stage_release/xkodr-resources/remote-agent/runtime" ]; then
    chmod -R a-w "$stage_release/xkodr-resources/remote-agent/runtime"
  fi

  if [ ! -f "$stage_release/bin/xkodr" ]; then
    [ -f "$stage_release/bin/xedoc" ] ||
      die "Archive is missing both bin/xkodr and bin/xedoc."
    cp "$stage_release/bin/xedoc" "$stage_release/bin/xkodr"
  fi
  [ -f "$stage_release/bin/xkodr-session" ] || die "Archive is missing bin/xkodr-session."
  [ -f "$stage_release/xkodr-path/rg" ] || die "Archive is missing xkodr-path/rg."
  chmod 0755 \
    "$stage_release/bin/xkodr" \
    "$stage_release/bin/xkodr-session" \
    "$stage_release/xkodr-path/rg"
  if [ -e "$stage_release/bin/xedoc" ] || [ -L "$stage_release/bin/xedoc" ]; then
    rm -f "$stage_release/bin/xedoc"
  fi
  ln -s "xkodr" "$stage_release/bin/xedoc"
  if [ -f "$stage_release/bin/xkodr-remote-agentd" ]; then
    chmod 0755 "$stage_release/bin/xkodr-remote-agentd"
  fi
  if [ -f "$stage_release/bin/xkodr-acp" ]; then
    chmod 0755 "$stage_release/bin/xkodr-acp"
  fi
  if [ -f "$stage_release/xkodr-resources/zsh/bin/zsh" ]; then
    chmod 0755 "$stage_release/xkodr-resources/zsh/bin/zsh"
  fi
  ln -sf "bin/xkodr" "$stage_release/xkodr"
  ln -sf "bin/xedoc" "$stage_release/xedoc"

  if [ -e "$release_dir" ] || [ -L "$release_dir" ]; then
    chmod -R u+w "$release_dir"
    rm -rf "$release_dir"
  fi
  mv "$stage_release" "$release_dir"
}

runtime_is_complete() {
  local runtime_dir="$1"
  local expected_target="$2"
  local expected_runtime_id="$3"
  local manifest target runtime_id file_count relative_path expected_digest actual_digest

  [ -f "$runtime_dir/model-router-runtime.json" ] &&
    manifest="$runtime_dir/model-router-runtime.json" &&
    target="$(runtime_manifest_field "$manifest" target)" &&
    runtime_id="$(runtime_manifest_field "$manifest" runtimeId)" &&
    [ "$target" = "$expected_target" ] &&
    [ "$runtime_id" = "$expected_runtime_id" ] || return 1

  file_count=0
  while IFS='|' read -r relative_path expected_digest; do
    [ -n "$relative_path" ] && [ -n "$expected_digest" ] || return 1
    case "/$relative_path/" in
      *"/../"* | //*) return 1 ;;
    esac
    [ -f "$runtime_dir/$relative_path" ] || return 1
    actual_digest="$(file_sha256 "$runtime_dir/$relative_path")"
    [ "$actual_digest" = "$expected_digest" ] || return 1
    file_count=$((file_count + 1))
  done <<EOF
$(runtime_manifest_files "$manifest")
EOF
  [ "$file_count" -gt 0 ]
}

runtime_manifest_field() {
  manifest="$1"
  field="$2"
  sed -n "s/^[[:space:]]*\"$field\":[[:space:]]*\"\([^\"]*\)\".*/\1/p" \
    "$manifest" | head -n 1
}

runtime_manifest_files() {
  manifest="$1"
  awk '
    /"files"[[:space:]]*:[[:space:]]*\{/ { in_files = 1; next }
    in_files && /^[[:space:]]*\}/ { exit }
    in_files {
      line = $0
      sub(/^[[:space:]]*"/, "", line)
      split(line, fields, /"[[:space:]]*:[[:space:]]*"/)
      if (length(fields) == 2) {
        path = fields[1]
        digest = fields[2]
        sub(/".*$/, "", digest)
        if (path !~ /(^|\/)__pycache__(\/|$)/ && path !~ /\.pyc$/) {
          print path "|" digest
        }
      }
    }
  ' "$manifest"
}

package_runtime_field() {
  package_metadata="$1"
  field="$2"
  awk -v requested_field="$field" '
    /"modelRouterRuntime"[[:space:]]*:[[:space:]]*\{/ { in_runtime = 1; next }
    in_runtime && /^[[:space:]]*\}/ { exit }
    in_runtime {
      line = $0
      sub(/^[[:space:]]*"/, "", line)
      split(line, fields, /"[[:space:]]*:[[:space:]]*"/)
      if (length(fields) == 2 && fields[1] == requested_field) {
        value = fields[2]
        sub(/".*$/, "", value)
        print value
        exit
      }
    }
  ' "$package_metadata"
}

validate_runtime_metadata() {
  runtime_id="$1"
  runtime_asset="$2"
  runtime_digest="$3"
  runtime_tag="$4"
  runtime_target="$5"
  runtime_id_digest="${runtime_id#*-sha256-}"

  case "$runtime_id" in
    r[0-9]*-sha256-*) ;;
    *) die "Package metadata has an invalid model-router runtime ID." ;;
  esac
  case "$runtime_id" in
    */* | *\\* | *..* | *[!0123456789abcdefghijklmnopqrstuvwxyz-]*)
      die "Package metadata has an invalid model-router runtime ID."
      ;;
  esac
  case "$runtime_id_digest" in
    *[!0123456789abcdef]* | "") die "Package metadata has an invalid model-router runtime ID." ;;
  esac
  [ "${#runtime_id_digest}" -eq 64 ] ||
    die "Package metadata has an invalid model-router runtime ID."
  case "$runtime_asset" in
    "xkodr-model-router-runtime-$runtime_target-$runtime_id.zip") ;;
    *) die "Package metadata has an invalid model-router runtime asset." ;;
  esac
  case "$runtime_tag" in
    "model-router-runtime-$runtime_id") ;;
    *) die "Package metadata has an invalid model-router runtime source release." ;;
  esac
  case "$runtime_digest" in
    *[!0123456789abcdef]* | "") die "Package metadata has an invalid model-router runtime SHA256." ;;
  esac
  [ "${#runtime_digest}" -eq 64 ] ||
    die "Package metadata has an invalid model-router runtime SHA256."
}

runtime_python() {
  release_dir="$1"
  runtime_dir="$2"

  bundled_python="$release_dir/xkodr-resources/remote-agent/runtime/python/bin/python3"
  if [ -x "$bundled_python" ]; then
    printf '%s\n' "$bundled_python"
    return
  fi

  if [ -x "$runtime_dir/python/python.exe" ]; then
    printf '%s\n' "$runtime_dir/python/python.exe"
  else
    printf '%s\n' "$runtime_dir/python/bin/python3"
  fi
}

install_router_runtime() {
  release_dir="$1"
  expected_target="$2"
  expected_runtime_id="$3"
  archive_path="$4"
  runtime_dir="$MODEL_ROUTER_RUNTIME_ROOT/$expected_target/$expected_runtime_id"
  stage_runtime="$MODEL_ROUTER_RUNTIME_ROOT/$expected_target/.${expected_runtime_id}.$$.staging"
  release_runtime_link="$release_dir/xkodr-resources/model-router/runtime"
  stage_link="$release_dir/xkodr-resources/model-router/.runtime.$$.staging"

  if runtime_is_complete "$runtime_dir" "$expected_target" "$expected_runtime_id"; then
    step "Reusing cached model-router runtime $expected_runtime_id"
  else
    rm -rf "$stage_runtime"
    mkdir -p "$stage_runtime"
    unzip -q "$archive_path" -d "$stage_runtime"
    runtime_is_complete "$stage_runtime" "$expected_target" "$expected_runtime_id" ||
      die "Model-router runtime archive is incomplete, invalid, or targets another platform."
    if [ -e "$runtime_dir" ] || [ -L "$runtime_dir" ]; then
      rm -rf "$runtime_dir"
    fi
    mkdir -p "$(dirname "$runtime_dir")"
    mv "$stage_runtime" "$runtime_dir"
  fi

  rm -f "$stage_link"
  ln -s "$runtime_dir" "$stage_link"
  if [ -e "$release_runtime_link" ] || [ -L "$release_runtime_link" ]; then
    rm -rf "$release_runtime_link"
  fi
  mv "$stage_link" "$release_runtime_link"
}

warm_router_runtime() {
  release_dir="$1"
  runtime_dir="$release_dir/xkodr-resources/model-router/runtime"
  runtime_real_dir="$(CDPATH='' cd "$runtime_dir" && pwd -P)"
  runtime_state_dir="$(dirname "$runtime_real_dir")"
  state_path="$runtime_state_dir/embedder-daemon.json"
  embedder="$release_dir/xkodr-resources/model-router/reference-router-embedder.py"
  python="$(runtime_python "$release_dir" "$runtime_dir")"

  [ -x "$python" ] && [ -f "$embedder" ] || return
  step "Starting model-router semantic runtime"
  if ! "$python" -B "$embedder" "$runtime_dir" \
    --start-daemon "$state_path"; then
    printf 'WARNING: Model-router semantic runtime did not start. Router diagnostics will report the failure.\n' >&2
  fi
}

update_current_link() {
  release_dir="$1"
  tmp_link="$STANDALONE_ROOT/.current.$$"

  mkdir -p "$STANDALONE_ROOT"
  replace_path_with_symlink \
    "$CURRENT_LINK" \
    "releases/$(basename "$release_dir")" \
    "$tmp_link"
}

update_experimental_link() {
  release_dir="$1"
  tmp_link="$STANDALONE_ROOT/.experimental.$$"

  mkdir -p "$STANDALONE_ROOT"
  replace_path_with_symlink \
    "$EXPERIMENTAL_LINK" \
    "releases/$(basename "$release_dir")" \
    "$tmp_link"
}

update_visible_command() {
  mkdir -p "$BIN_DIR"
  tmp_xkodr_link="$BIN_DIR/.xkodr.$$"
  tmp_link="$BIN_DIR/.xedoc.$$"
  tmp_session_link="$BIN_DIR/.xkodr-session.$$"
  tmp_legacy_session_link="$BIN_DIR/.xedoc-session.$$"
  tmp_remote_agent_link="$BIN_DIR/.xkodr-remote-agentd.$$"
  tmp_acp_link="$BIN_DIR/.xkodr-acp.$$"
  tmp_legacy_remote_agent_link="$BIN_DIR/.xedoc-remote-agentd.$$"

  xkodr_entrypoint="$CURRENT_LINK/bin/xkodr"
  replace_path_with_symlink "$XKODR_BIN_PATH" "$xkodr_entrypoint" "$tmp_xkodr_link"
  replace_path_with_symlink "$BIN_PATH" "$xkodr_entrypoint" "$tmp_link"
  replace_path_with_symlink \
    "$SESSION_CONTROL_BIN_PATH" \
    "$CURRENT_LINK/bin/xkodr-session" \
    "$tmp_session_link"
  if [ -x "$CURRENT_LINK/bin/xkodr-session" ]; then
    replace_path_with_symlink \
      "$BIN_DIR/xedoc-session" \
      "$CURRENT_LINK/bin/xkodr-session" \
      "$tmp_legacy_session_link"
  fi
  if [ -x "$CURRENT_LINK/bin/xkodr-remote-agentd" ]; then
    replace_path_with_symlink \
      "$REMOTE_AGENT_BIN_PATH" \
      "$CURRENT_LINK/bin/xkodr-remote-agentd" \
      "$tmp_remote_agent_link"
    replace_path_with_symlink \
      "$BIN_DIR/xedoc-remote-agentd" \
      "$CURRENT_LINK/bin/xkodr-remote-agentd" \
      "$tmp_legacy_remote_agent_link"
  elif [ "$(readlink "$REMOTE_AGENT_BIN_PATH" 2>/dev/null || true)" = \
    "$CURRENT_LINK/bin/xkodr-remote-agentd" ]; then
    rm -f "$REMOTE_AGENT_BIN_PATH"
  fi
  if [ -x "$CURRENT_LINK/bin/xkodr-acp" ]; then
    replace_path_with_symlink \
      "$ACP_BIN_PATH" \
      "$CURRENT_LINK/bin/xkodr-acp" \
      "$tmp_acp_link"
  elif [ "$(readlink "$ACP_BIN_PATH" 2>/dev/null || true)" = \
    "$CURRENT_LINK/bin/xkodr-acp" ]; then
    rm -f "$ACP_BIN_PATH"
  fi
  # Older releases shipped a xkodr-code-mode-host symlink; drop it if stale.
  if [ "$(readlink "$BIN_DIR/xkodr-code-mode-host" 2>/dev/null || true)" = \
    "$CURRENT_LINK/bin/xkodr-code-mode-host" ]; then
    rm -f "$BIN_DIR/xkodr-code-mode-host"
  fi
}

update_experimental_visible_command() {
  mkdir -p "$BIN_DIR"
  tmp_xkodr_link="$BIN_DIR/.xkodr-experimental.$$"
  tmp_link="$BIN_DIR/.xedoc-experimental.$$"
  tmp_session_link="$BIN_DIR/.xkodr-session-experimental.$$"

  xkodr_entrypoint="$EXPERIMENTAL_LINK/bin/xkodr"
  replace_path_with_symlink \
    "$EXPERIMENTAL_XKODR_BIN_PATH" \
    "$xkodr_entrypoint" \
    "$tmp_xkodr_link"
  replace_path_with_symlink \
    "$EXPERIMENTAL_BIN_PATH" \
    "$xkodr_entrypoint" \
    "$tmp_link"
  replace_path_with_symlink \
    "$EXPERIMENTAL_SESSION_CONTROL_BIN_PATH" \
    "$EXPERIMENTAL_LINK/bin/xkodr-session" \
    "$tmp_session_link"
}

configure_host_push() (
  set +x
  push_release="$CURRENT_LINK"
  [ "$EXPERIMENTAL" = false ] || push_release="$EXPERIMENTAL_LINK"
  push_command="$push_release/bin/xkodr-remote-agentd"
  [ -x "$push_command" ] || return 0
  # Older/local packages may predate automatic APNs setup.
  "$push_command" apns --help >/dev/null 2>&1 || return 0
  if "$push_command" apns check --xkodr-home "$XKODR_HOME_DIR" >/dev/null 2>&1; then
    step "Host push credentials are ready"
    return 0
  else
    push_status="$?"
  fi
  if [ "$push_status" -ne 2 ]; then
    printf 'WARNING: Existing host push credentials could not be validated; leaving them unchanged without contacting 1Password.\n' >&2
    return 0
  fi
  step "Provisioning missing host push credentials"
  if ! command -v op >/dev/null 2>&1; then
    for op_dir in /opt/homebrew/bin /usr/local/bin; do
      if [ -x "$op_dir/op" ]; then
        PATH="$op_dir:$PATH"
        export PATH
        break
      fi
    done
  fi
  if ! command -v op >/dev/null 2>&1; then
    printf 'WARNING: Host push is unavailable: 1Password CLI was not found in PATH or standard Homebrew locations; signing keys cannot be retrieved.\n' >&2
    return 0
  fi
  # apns setup discovers the op accounts and asks for 1Password approval.
  if ! prompt_user_available; then
    printf 'WARNING: Host push is unavailable: 1Password sign-in approval requires an interactive terminal.\n' >&2
    return 0
  fi
  if ! "$push_command" apns setup --xkodr-home "$XKODR_HOME_DIR" </dev/tty; then
    printf 'WARNING: Host push credential provisioning failed; no manual APNs configuration is needed, but signing-key access is required.\n' >&2
  fi
)

cleanup() {
  if [ -n "$tmp_dir" ]; then
    rm -rf "$tmp_dir"
  fi
}

print_path_note() {
  case ":$PATH:" in
    *":$BIN_DIR:"*)
      step "$BIN_DIR is already on PATH"
      ;;
    *)
      step "Add $BIN_DIR to PATH, or run: $XKODR_BIN_PATH"
      ;;
  esac
}

print_zshrc_app_server_instructions() {
  case "$zshrc_app_server_action" in
    launchagent)
      step "App-server startup is configured with $LAUNCH_AGENT_PATH"
      ;;
    systemd)
      step "App-server startup is configured with $SYSTEMD_USER_SERVICE_PATH"
      ;;
    added)
      step "App-server startup was added to $ZSHRC_PATH"
      ;;
    updated)
      step "App-server startup was updated in $ZSHRC_PATH"
      ;;
    configured)
      step "App-server startup is already configured in $ZSHRC_PATH"
      ;;
    disabled)
      step "App-server startup remains disabled by your saved installer choice"
      ;;
  esac
}

install_macos_app() {
  [ "$(uname -s)" = Darwin ] || return 0
  [ "$RELEASE_REPO" = apohl79/xkodr ] || return 0
  [ -z "$LOCAL_ZIP" ] || return 0
  [ "$EXPERIMENTAL" = false ] || return 0
  case "$tag" in
    *-alpha* | *-beta*) return 0 ;;
  esac
  prompt_user_available || return 0
  if ! prompt_yes_no "Install or update the Xkodr macOS app from Homebrew (adds the apohl79/xkodr tap and trusts its cask)?"; then
    step "Skipping Xkodr macOS app installation"
    return 0
  fi

  if ! command -v brew >/dev/null 2>&1; then
    PATH="$PATH:/opt/homebrew/bin:/usr/local/bin"
    export PATH
  fi
  if ! command -v brew >/dev/null 2>&1; then
    printf 'WARNING: Homebrew is not installed; skipping the Xkodr macOS app.\n' >&2
    return 0
  fi

  step "Adding Homebrew tap apohl79/xkodr"
  if ! brew tap apohl79/xkodr; then
    printf 'WARNING: Could not add the apohl79/xkodr Homebrew tap; the Xkodr CLI remains installed.\n' >&2
    return 0
  fi

  step "Updating Homebrew metadata"
  if ! brew update; then
    printf 'WARNING: Could not update Homebrew metadata; skipping the Xkodr macOS app. The Xkodr CLI remains installed.\n' >&2
    return 0
  fi

  step "Trusting Homebrew cask apohl79/xkodr/xkodr"
  if ! brew trust --cask apohl79/xkodr/xkodr; then
    printf 'WARNING: Could not trust the Xkodr Homebrew cask; the CLI remains installed.\n' >&2
    return 0
  fi

  brew_action=install
  if brew list --cask xkodr >/dev/null 2>&1; then
    brew_action=upgrade
  fi
  step "Installing or updating the Xkodr macOS app"
  if ! brew "$brew_action" --cask apohl79/xkodr/xkodr; then
    printf 'WARNING: Could not install or update the Xkodr macOS app; the Xkodr CLI remains installed.\n' >&2
    return 0
  fi
  step "Xkodr macOS app installed"
}

install_linux_app() {
  [ "$(uname -s)" = Linux ] || return 0
  [ -z "$LOCAL_ZIP" ] || return 0
  [ "$EXPERIMENTAL" = false ] || return 0
  case "$tag" in
    *-alpha* | *-beta*) return 0 ;;
  esac
  prompt_user_available || return 0
  if ! prompt_yes_no "Install or update the Xkodr desktop app?"; then
    step "Skipping Xkodr desktop app installation"
    return 0
  fi

  case "$(uname -m)" in
    arm64 | aarch64) app_arch=aarch64 ;;
    x86_64 | amd64) app_arch=x86_64 ;;
    *)
      printf 'WARNING: The Xkodr desktop app does not support %s; the Xkodr CLI remains installed.\n' "$(uname -m)" >&2
      return 0
      ;;
  esac
  app_sudo=""
  [ "$(id -u)" = 0 ] || app_sudo=sudo
  if command -v apt-get >/dev/null 2>&1 && { [ -z "$app_sudo" ] || command -v sudo >/dev/null 2>&1; }; then
    app_format=deb
  else
    app_format=AppImage
  fi
  app_asset="xkodr-desktop-${tag#v}-linux-$app_arch.$app_format"
  if ! app_url="$(release_url_for_asset "$tag" "$app_asset")" ||
    ! app_digest="$(release_asset_digest "$tag" "$app_asset")"; then
    printf 'WARNING: Release %s has no Xkodr desktop app for this system; the Xkodr CLI remains installed.\n' "$tag" >&2
    return 0
  fi
  app_file="$tmp_dir/$app_asset"
  download_file "$app_url" "$app_file"
  verify_archive_digest "$app_file" "$app_digest"

  if [ "$app_format" = deb ]; then
    step "Updating apt package lists"
    $app_sudo apt-get update ||
      printf 'WARNING: Could not update apt package lists; trying the installation anyway.\n' >&2
    step "Installing $app_asset with apt-get"
    if ! $app_sudo apt-get install -y "$app_file"; then
      printf 'WARNING: Could not install the Xkodr desktop app; the Xkodr CLI remains installed.\n' >&2
      return 0
    fi
    step "Xkodr desktop app installed; start it from your app launcher or with xkodr-desktop"
    return 0
  fi

  app_path="$BIN_DIR/xkodr-desktop"
  step "Installing $app_asset to $app_path"
  mkdir -p "$BIN_DIR"
  chmod 755 "$app_file"
  mv -f "$app_file" "$app_path"
  app_entries="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
  mkdir -p "$app_entries"
  cat >"$app_entries/xkodr-desktop.desktop" <<EOF
[Desktop Entry]
Name=Xkodr
Comment=Xkodr host GUI app
Exec="$app_path" %U
Terminal=false
Type=Application
Categories=Development;
EOF
  step "Xkodr desktop app installed; the AppImage needs FUSE (fusermount) to start"
}

validate_repo "$RELEASE_REPO"
gui_progress 5

if [ "$EXPERIMENTAL" = true ] && [ -z "$LOCAL_ZIP" ]; then
  die "--experimental requires --local-zip."
fi

if [ "$CHECK_ONLY" = false ]; then
  stop_legacy_xedoc
  migrate_legacy_home
  uninstall_legacy_xedoc
  XKODR_HOME="$XKODR_HOME_DIR"
  XEDOC_HOME="$XKODR_HOME_DIR"
  export XKODR_HOME XEDOC_HOME
fi

if [ -n "$LOCAL_ZIP" ]; then
  require_command unzip
  prepare_local_package
fi

tag="$(current_release_tag)"
target="$(detect_target)"
release_version="${tag#v}"
asset="xkodr-$target-$release_version.zip"
release_name="$release_version-$target"
if [ "$EXPERIMENTAL" = true ]; then
  release_name="$release_name-experimental"
fi
release_dir="$RELEASES_DIR/$release_name"

if [ -n "$LOCAL_ZIP" ]; then
  local_digest="$(file_sha256 "$LOCAL_ZIP")"
  step "Found local Xkodr package"
  printf 'Package:    %s\n' "$LOCAL_ZIP"
  printf 'SHA256:     %s\n' "$local_digest"
else
  download_url="$(release_url_for_asset "$tag" "$asset")"
  expected_digest="$(release_asset_digest "$tag" "$asset")"
  step "Found Xkodr release asset"
  printf 'Repository: %s\n' "$RELEASE_REPO"
  printf 'Asset:      %s\n' "$asset"
  printf 'SHA256:     %s\n' "$expected_digest"
  printf 'URL:        %s\n' "$download_url"
fi
printf 'Tag:        %s\n' "$tag"
printf 'Target:     %s\n' "$target"

if [ "$CHECK_ONLY" = true ]; then
  exit 0
fi

if app_server_is_running; then
  app_server_was_running=true
fi

require_command mktemp
require_command unzip

tmp_dir="$(mktemp -d)"
trap cleanup EXIT INT TERM

if [ -n "$LOCAL_ZIP" ] || ! release_dir_is_complete "$release_dir" "$release_name"; then
  gui_progress 10
  if [ -n "$LOCAL_ZIP" ]; then
    archive_path="$LOCAL_ZIP"
    step "Installing local package ZIP"
  else
    archive_path="$tmp_dir/$asset"
    step "Downloading $asset"
    download_file "$download_url" "$archive_path"
    verify_archive_digest "$archive_path" "$expected_digest"
  fi

  gui_progress 25
  step "Installing standalone package to $release_dir"
  install_zip_release "$release_dir" "$archive_path"
fi

gui_progress 40
router_runtime_id="$(package_runtime_field "$release_dir/xkodr-package.json" runtimeId)"
router_runtime_asset="$(package_runtime_field "$release_dir/xkodr-package.json" assetName)"
router_runtime_digest="$(package_runtime_field "$release_dir/xkodr-package.json" sha256)"
router_runtime_tag="$(package_runtime_field "$release_dir/xkodr-package.json" sourceReleaseTag)"

if [ -n "$router_runtime_id" ] || [ -n "$router_runtime_asset" ] || \
  [ -n "$router_runtime_digest" ] || [ -n "$router_runtime_tag" ]; then
  [ -n "$router_runtime_id" ] && [ -n "$router_runtime_asset" ] &&
    [ -n "$router_runtime_digest" ] && [ -n "$router_runtime_tag" ] ||
    die "Package metadata has an incomplete model-router runtime reference."
  validate_runtime_metadata \
    "$router_runtime_id" \
    "$router_runtime_asset" \
    "$router_runtime_digest" \
    "$router_runtime_tag" \
    "$target"

  if ! runtime_is_complete \
    "$MODEL_ROUTER_RUNTIME_ROOT/$target/$router_runtime_id" \
    "$target" \
    "$router_runtime_id"; then
  if [ -n "$LOCAL_ZIP" ]; then
      router_runtime_archive="$(local_runtime_archive "$router_runtime_asset")"
      [ -f "$router_runtime_archive" ] ||
        die "Local model-router runtime archive does not exist: $router_runtime_archive"
      verify_archive_digest "$router_runtime_archive" "$router_runtime_digest"
      step "Installing local model-router runtime"
  else
    router_runtime_archive="$tmp_dir/$router_runtime_asset"
      router_runtime_url="$(release_url_for_asset "$router_runtime_tag" "$router_runtime_asset")"
    step "Downloading $router_runtime_asset"
    download_file "$router_runtime_url" "$router_runtime_archive"
    verify_archive_digest "$router_runtime_archive" "$router_runtime_digest"
  fi
  else
    router_runtime_archive=""
  fi
  if [ -n "$router_runtime_archive" ]; then
    install_router_runtime \
      "$release_dir" \
      "$target" \
      "$router_runtime_id" \
      "$router_runtime_archive"
  else
    install_router_runtime \
      "$release_dir" \
      "$target" \
      "$router_runtime_id" \
      /dev/null
  fi
  if [ "$EXPERIMENTAL" = false ]; then
    restart_model_router_daemon "$release_dir"
  fi
  if [ "$skip_model_router_warm" = false ]; then
    warm_router_runtime "$release_dir"
  else
    step "Skipping model-router semantic runtime warmup because the existing daemon was left running"
  fi
else
  step "Package has no model-router runtime reference; semantic routing is unavailable"
fi

gui_progress 60
if [ "$EXPERIMENTAL" = true ]; then
  update_experimental_link "$release_dir"
  update_experimental_visible_command
  "$EXPERIMENTAL_XKODR_BIN_PATH" --version >/dev/null
  "$EXPERIMENTAL_BIN_PATH" --version >/dev/null
else
  update_current_link "$release_dir"
  update_visible_command
  "$XKODR_BIN_PATH" --version >/dev/null
  "$BIN_PATH" --version >/dev/null
  marketplace_json="$("$XKODR_BIN_PATH" plugin marketplace list --json)" ||
    die "Could not inspect configured plugin marketplaces."
  e47_source="$(printf '%s' "$marketplace_json" | python3 -c '
import json, sys
marketplaces = json.load(sys.stdin)["marketplaces"]
for marketplace in marketplaces:
    if marketplace["name"] == "e47":
        print(marketplace.get("marketplaceSource", {}).get("sourceType", "unknown"))
        break
')"
  case "$e47_source" in
    git)
      step "Updating the e47 plugin marketplace"
      "$XKODR_BIN_PATH" plugin marketplace upgrade e47 ||
        die "Could not update the e47 plugin marketplace."
      ;;
    "") ;;
    local)
      printf 'WARNING: The e47 marketplace uses a local source; update that checkout yourself (git pull) to get the Xkodr plugins.\n' >&2
      ;;
    *) die "The e47 marketplace uses a $e47_source source; update that source to the Xkodr version before continuing." ;;
  esac
  configure_app_server_startup
  configure_first_run_host_gui
  if [ "$app_server_restart_pending" != true ]; then
    restart_running_app_server
  fi
fi

gui_progress 70
configure_host_push
restart_app_server_through_launch_agent
restart_bridge_connectors
ensure_latest_services_running

gui_progress 85
# Deploy statusline script
STATUSLINE_DST="$XKODR_HOME_DIR/statusline.sh"
STATUSLINE_SRC="$repo_root/scripts/statusline.sh"
if [ ! -f "$STATUSLINE_SRC" ] && [ -z "$LOCAL_ZIP" ]; then
  STATUSLINE_SRC="$tmp_dir/statusline.sh"
  STATUSLINE_URL="https://raw.githubusercontent.com/$RELEASE_REPO/$tag/scripts/statusline.sh"
  step "Downloading statusline script"
  download_file "$STATUSLINE_URL" "$STATUSLINE_SRC"
fi
if [ -f "$STATUSLINE_SRC" ]; then
  if [ ! -f "$STATUSLINE_DST" ]; then
    deploy_statusline=true
  elif cmp -s "$STATUSLINE_SRC" "$STATUSLINE_DST"; then
    step "Statusline script is up to date"
    deploy_statusline=false
  elif prompt_user_available; then
    if prompt_yes_no "The statusline script changed. Update $STATUSLINE_DST?"; then
      deploy_statusline=true
    else
      step "Keeping existing statusline script at $STATUSLINE_DST"
      deploy_statusline=false
    fi
  else
    step "Keeping existing statusline script at $STATUSLINE_DST"
    deploy_statusline=false
  fi
  if [ "$deploy_statusline" = true ]; then
    step "Deploying statusline script to $STATUSLINE_DST"
    mkdir -p "$XKODR_HOME_DIR"
    cp "$STATUSLINE_SRC" "$STATUSLINE_DST"
    chmod +x "$STATUSLINE_DST"
  fi
elif [ -n "$LOCAL_ZIP" ]; then
  step "Skipping statusline script for local package"
fi

print_path_note
if [ "$EXPERIMENTAL" = false ]; then
  print_zshrc_app_server_instructions
fi
gui_progress 95
install_macos_app
install_linux_app
if [ -e "$HOME/.xedoc" ] || [ -L "$HOME/.xedoc" ]; then
  die "Legacy home $HOME/.xedoc reappeared after migration; stop the process recreating it."
fi
printf 'Xkodr CLI %s installed successfully; the xedoc compatibility command is also available.\n' "$release_version"
gui_progress 100
