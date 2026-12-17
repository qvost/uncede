# Local release12 verification

This record covers the local Uncede 0.1.0 binary bundle built from the current working tree on 2026-12-12. The source tree is dirty. No commit, tag, push, upload, or publication was made. The [machine-readable record](verification-release12.json) contains command receipts and evidence digests.

## Package and source

The archive is `../.uncede-work/releases/uncede-local-12-linux-x86_64.tar.gz`. Its SHA-256 is `04be4701c39511389c0088f0b9a0f97a082b4580bf757b053fdf15576e94eeea`. The adjacent `.sha256` file records that digest. The archive contains the CLI, standalone checker, internal checksums, license, glossary, and bundle instructions.

The working source map is `.uncede-work/release-readiness/final-01/source-map-final.json`, SHA-256 `39e995873f14e75795607796625aa8c517326f2c956aed783d46f0649a997aad`. It records 256 files at HEAD `ced48dbac38556c7ba7f67f95a6201b3a7757262`. The map excludes `.git`, `.uncede-work`, `.plannotator`, `plans`, `docs/research`, and this release's self-referential verification files. The map records a dirty worktree and clean index.

| Binary | Bytes | SHA-256 | Compiler |
| --- | ---: | --- | --- |
| `bin/uncede` | 11248536 | `601cc0873317c8f3b9c93ab4331d48d7885d0c367f53651d81532aaae0176107` | Rust 1.99.1, locked workspace build |
| `bin/exitcheck` | 5900352 | `0fb9c4ef97a8c826596e62409e92419734c5f3843d9b2c6d76a9f4fea0530d20` | Rust 1.89.0, independent checker build |

The checker build copied 24 files from `artifact` and `check`, used 154 locked dependency packages, and passed the declared Rust 1.89 MSRV. It used a separate target and dependency lock subset. This does not establish hostile toolchain isolation or cross-machine reproducibility.

## Checks

| Check | Result | Evidence |
| --- | --- | --- |
| Rust workspace tests with Rust 1.89.0 | 211 passed, 0 failed | `.uncede-work/release-readiness/final-01/rust189-tests.log` |
| Strict workspace Clippy for all targets | Passed with `-D warnings` | `.uncede-work/release-readiness/final-01/clippy-final.log` |
| `cargo fmt --all -- --check` | Passed | `.uncede-work/release-readiness/final-01/fmt-release-final.log` |
| Benchmark Python suite | 180 passed, 0 failed | `.uncede-work/release-readiness/final-01/python-benchmarks-final-02.log` |
| Tool Python suite | 22 passed, 0 failed | `.uncede-work/release-readiness/final-01/python-tools-final-02.log` |
| `git diff --check` | Passed | `.uncede-work/release-readiness/final-01/diff-check-release12.log` |

The extracted archive passed its member checksums. The packaged CLI passed version and help checks, imported the synthetic fixture, inspected it, and produced a ready assessment. The packaged standalone checker passed its help check.

## Fixes made for this package

- The fault proxy now finds a lost response on any action in a batched Grist apply request.
- The native source checker expands compact stored evaluations before comparing them with checker output. The performance validator uses the same expansion code.
- The structural-only reference case no longer passes a destination probe grant.
- Offline tools require an explicit authorized workspace. The final native runs used owner-only workspace 5.
- The independent checker build records MSRV status from the compiler version it actually ran.
- The benchmark test closes its SQLite connection. The final Python suites completed without warnings.

## Native and recovery checks

All new native destination writes used owner-only disposable Grist workspace 5. Historical workspace 4 was not used. The preflight and each restore checked owner access. No live Notion request was made.

The synthetic-source native integration passed 112 assertions across 11 new documents. It covered native backup and restore, lost-response handling, an owner edit during a write, and creation recovery controls.

The retained-source controls passed 74 assertions across 10 new documents. They used retained native source observations and declared edit traces. These checks cover that evidence subset only.

Offline restore passed 35 assertions. The restore after a real managed Grist process restart passed 35 more. The old process exited, the old listener refused connections, and all nine observed native paths matched after restart. The worker and CLI could not reach `1.1.1.1:443`. The Grist host and lifecycle controller stayed outside that network namespace.

The native runs created 35 owner-only test documents in workspace 5, including documents from failed intermediate control attempts. The documents and their local evidence remain for review. No documents outside workspace 5 were addressed.

The managed Grist server was stopped after verification. No application route remains. The shared TLS proxy was left running.

## Limits

The two offline recovery runs use synthetic source data, so their native source equivalence is unverified. The retained-source controls do not establish current live Notion behavior or unrestricted source equivalence. The disposable Grist fixture uses trusted formulas with its Python sandbox disabled. These checks do not establish production sandbox security.

The archive is a local binary bundle from an uncommitted tree. It is not a public release.
