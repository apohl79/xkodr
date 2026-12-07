#![allow(clippy::expect_used)]

use std::process::Command;

use divan::Bencher;

fn main() {
    divan::main();
}

/// Exercises the Bazel-backed end-to-end benchmark path with a cheap,
/// deterministic Xkodr invocation. Richer scenarios can add separate
/// benchmark binaries without making the shared harness depend on them.
#[divan::bench(sample_count = 20, sample_size = 1)]
fn xedoc_help(bencher: Bencher) {
    let xkodr = xkodr_utils_cargo_bin::cargo_bin("xkodr")
        .expect("xkodr binary should be available through Bazel runfiles");

    bencher.bench_local(move || {
        let output = Command::new(&xkodr)
            .arg("--help")
            .output()
            .expect("xkodr --help should run");
        assert!(output.status.success(), "xkodr --help should succeed");
    });
}
