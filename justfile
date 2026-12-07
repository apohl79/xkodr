set working-directory := "xkodr-rs"
set positional-arguments

export JUST_SHELL := justfile_directory() / "scripts/just-shell.py"

set shell := ["python3", "-c", 'import os, runpy; runpy.run_path(os.environ["JUST_SHELL"], run_name="__main__")']
set windows-shell := ["python", "-c", 'import os, runpy; runpy.run_path(os.environ["JUST_SHELL"], run_name="__main__")']

python := if os_family() == "windows" { "python" } else { "python3" }

# Display help
help:
    just -l

# `xkodr`

alias c := xkodr

xkodr *args:
    cargo run --bin xkodr -- {args}

# `xkodr exec`
exec *args:
    cargo run --bin xkodr -- exec {args}

# Start `xkodr exec-server` and run xkodr-tui.
[no-cd]
[positional-arguments]
[unix]
tui-with-exec-server *args:
    {{ justfile_directory() }}/scripts/run_tui_with_exec_server.sh "$@"

# Run the CLI version of the file-search crate.
file-search *args:
    cargo run --bin xkodr-file-search -- {args}

# Build the CLI and run the app-server test client
app-server-test-client *args:
    cargo build -p xkodr-cli
    cargo run -p xkodr-app-server-test-client -- --xkodr-bin ./target/debug/xkodr {args}

# Format the justfile, Rust, Bazel/Starlark, and Python scripts.
fmt:
    @{{ python }} ../scripts/format.py

# Check formatting without modifying files.
fmt-check:
    @{{ python }} ../scripts/format.py --check

fix *args:
    cargo clippy --fix --allow-dirty {args}

clippy *args:
    cargo clippy {args}

[unix]
install:
    rustup show active-toolchain
    cargo fetch

[windows]
install:
    #!powershell.exe -File
    $pwsh = Get-Command pwsh.exe -ErrorAction SilentlyContinue
    if (-not $pwsh) {
        winget install --exact --id Microsoft.PowerShell --source winget --accept-package-agreements --accept-source-agreements
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    }
    rustup show active-toolchain
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    cargo fetch
    exit $LASTEXITCODE

# Run one explicitly selected behavioral target, optionally filtered to a scenario.
test target *args:
    {{ python }} ../scripts/run_bazel_test.py "{{ target }}" {args}

# Run from the repository root so scripts that resolve paths from `cwd` see

# the same layout they use in GitHub Actions.
[no-cd]
test-github-scripts:
    {{ python }} {{ justfile_directory() }}/.github/scripts/test_run_bazel_with_buildbuddy.py

# Run explicit workspace benchmark targets.
bench *args:
    cargo bench --workspace --bench '*' {args}

# Run benchmark targets once to ensure they start successfully.
bench-smoke:
    just bench -- --test

# Run Bazel-backed end-to-end macrobenchmarks with optimized binaries.
bench-e2e:
    # Keep measured binaries comparable to production-style optimized builds.
    bazel test --compilation_mode=opt --cache_test_results=no --test_output=streamed //xkodr-rs:e2e-benchmarks

# Run Bazel-backed end-to-end macrobenchmarks once per case with release-like

# Rust cfg paths but fastbuild codegen.
bench-e2e-smoke:
    # Avoid optimizer cost because smoke runs only check that benchmarks work.
    # Compile target Rust code through the same release-only cfg paths as opt.
    # Compile exec-platform Rust tools through those release-only cfg paths too.
    bazel test --compilation_mode=fastbuild --@rules_rust//rust/settings:extra_rustc_flag=-Cdebug-assertions=no --@rules_rust//rust/settings:extra_exec_rustc_flag=-Cdebug-assertions=no --cache_test_results=no --test_output=streamed --test_arg=--test //xkodr-rs:e2e-benchmarks

# Build and run Xkodr from source using Bazel.
# On Unix, use `[no-cd]` and `--run_under="cd $PWD &&"` to ensure Bazel runs

# the command in the current working directory.
[no-cd]
[unix]
bazel-xkodr *args:
    bazel run //xkodr-rs/cli:xkodr --run_under="cd $PWD &&" -- "$@"

[windows]
bazel-xkodr *args:
    bazel run //xkodr-rs/cli:xkodr --run_under='cd /d "{{ invocation_directory_native() }}" &&' -- @($args | Select-Object -Skip 1)

[no-cd]
bazel-lock-update:
    bazel mod deps --lockfile_mode=update

[no-cd]
[unix]
bazel-lock-check:
    {{ justfile_directory() }}/scripts/check-module-bazel-lock.sh

[windows]
bazel-lock-check:
    bazel mod deps --lockfile_mode=error; if ($LASTEXITCODE -ne 0) { Write-Error "MODULE.bazel.lock is out of date. Run 'just bazel-lock-update' and commit the updated lockfile."; exit 1 }

bazel-test target *args:
    bazel test --test_output=errors "{{ target }}" {args}

# Run one exact core integration test without Bazel's retry loop.
[no-cd]
core-test target filter:
    bazel test --config=buildbuddy-openai-rbe --flaky_test_attempts=1 --cache_test_results=no --test_sharding_strategy=disabled --test_output=errors "{{ target }}" --test_arg="{{ filter }}" --test_arg=--exact

[no-cd]
[unix]
bazel-clippy:
    bazel_targets="$({{ justfile_directory() }}/scripts/list-bazel-clippy-targets.sh)" && bazel build --config=clippy -- ${bazel_targets}

[no-cd]
[unix]
bazel-argument-comment-lint:
    bazel build --config=argument-comment-lint -- $({{ justfile_directory() }}/tools/argument-comment-lint/list-bazel-targets.sh)

build-for-release:
    bazel build //xkodr-rs/cli:release_binaries

# Build a Developer ID-signed local Xkodr binary outside Bazel's output tree.
[no-cd]
build-signed-local *args:
    python3 {{ justfile_directory() }}/scripts/build_xkodr_signed_local.py {{ args }}

# Run the MCP server
mcp-server-run *args:
    cargo run -p xkodr-mcp-server -- {args}

# Regenerate the json schema for config.toml from the current config types.
write-config-schema:
    cargo run -p xkodr-core --bin xkodr-write-config-schema

# Regenerate vendored app-server protocol schema artifacts.
write-app-server-schema *args:
    cargo run -p xkodr-app-server-protocol --bin write_schema_fixtures -- {args}

[no-cd]
write-hooks-schema:
    cargo run --manifest-path {{ justfile_directory() }}/xkodr-rs/Cargo.toml -p xkodr-hooks --bin write_hooks_schema_fixtures

# Run the argument-comment Dylint checks across xkodr-rs.
[no-cd]
[unix]
argument-comment-lint *args:
    if [ "$#" -eq 0 ]; then \
      bazel build --config=argument-comment-lint -- $({{ justfile_directory() }}/tools/argument-comment-lint/list-bazel-targets.sh); \
    else \
      {{ justfile_directory() }}/tools/argument-comment-lint/run-prebuilt-linter.py "$@"; \
    fi

[no-cd]
argument-comment-lint-from-source *args:
    {{ python }} {{ justfile_directory() }}/tools/argument-comment-lint/run.py {args}

# Tail logs from the state SQLite database
[unix]
log *args:
    if [ "${1:-}" = "--" ]; then shift; fi; cargo run -p xkodr-state --bin logs_client -- "$@"

[windows]
log *args:
    $forwarded_args = @($args | Select-Object -Skip 1); if ($forwarded_args.Count -gt 0 -and $forwarded_args[0] -eq "--") { $forwarded_args = @($forwarded_args | Select-Object -Skip 1) }; cargo run -p xkodr-state --bin logs_client -- @forwarded_args
