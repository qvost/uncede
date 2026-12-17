# v0.1.0 release verification

The [public v0.1.0 release](https://github.com/qvost/uncede/releases/tag/v0.1.0) contains the local Uncede CLI and standalone checker for Linux x86_64 GNU. The annotated Git tag identifies the committed source. `source-map.json` lists the tracked source files and their SHA-256 digests. `release-verification.json` binds the binaries, archive, checks, and compiler versions to that commit.

## Fresh checks

Before packaging, the source passed:

- 211 Rust workspace tests with the declared Rust 1.89.0 minimum.
- 180 benchmark Python tests and 22 tool Python tests.
- Strict workspace Clippy for all targets with `-D warnings`.
- Rust formatting and Git whitespace checks.
- The offline source-control self-check and retained source-evidence integrity inspection.

The CLI is built from the locked workspace. `tools/build_checker.py` separately copies only `artifact` and `check`, selects their locked dependencies, and builds `exitcheck` without the capture, migration, or CLI crates. Its result records the actual compiler and whether it matches the declared minimum.

The archive verification checks safe member paths, the internal checksums, binary help and version output, synthetic capture import, integrity inspection, and assessment. Publication verification downloads the assets from GitHub and checks their bytes and the packaged workflow again. Exact commands, exit codes, timestamps, and outcomes are retained in the release evidence.

An initial Clippy invocation encountered an existing broken `target/debug` symlink to an expired temporary cache. The passing check and release build use a separate directory under `.uncede-work/releases/`. The old cache paths remain unchanged.

## Historical native evidence

The Rust, benchmark, and tool source files match the corresponding inputs in the [local release12 verification](verification-release12.md). That record retains 112 synthetic-source native integration assertions, 74 retained-native-source control assertions, 35 offline restore assertions, and 35 restore-after-backend-restart assertions. Those native checks were not rerun for public packaging. No live Notion request was made during this release.

The local native captures, document backups, and account receipts remain private. The published verification records establish their recorded digests and scope, not public access to their contents or independent reproduction of the historical service runs.

## Download and verify

Download `uncede-0.1.0-linux-x86_64-gnu.tar.gz` and `SHA256SUMS` from the release page into the same directory:

```sh
sha256sum --check --ignore-missing SHA256SUMS
tar -xzf uncede-0.1.0-linux-x86_64-gnu.tar.gz
cd uncede-0.1.0-linux-x86_64-gnu
sha256sum --check SHA256SUMS
bin/uncede --version
bin/exitcheck --help
```

The archive includes the synthetic Customers/Tasks fixture and instructions for a local capture and assessment without accounts or a running Grist server. Native migration requires an authorized, owner-only disposable Grist workspace as described in the root README.

## Limits

The GNU binaries are verified on the build host. Their required glibc symbol versions are recorded in `release-verification.json`. Compatibility with older glibc versions, other Linux distributions, other architectures, macOS, and Windows is unverified. Source builds require Rust 1.89 or newer.

This release retains the bounded behavior profiles and recovery assumptions documented in the root README. General Notion formulas, page bodies, rich text formatting, unrestricted workspace migration, current live Notion equivalence, and production Grist sandbox security are not established. The earlier performance measurements remain historical and are not new release benchmarks.
