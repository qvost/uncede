# Release10 verification status

This record documents the accepted `release10` verification built on the retained `release09` baseline (`b5829c71f3cf131edf15a245b6b925987c11456b`). The sanitized machine-readable record is [verification-release10.json](verification-release10.json), and the historical `release09` record remains untouched in [verification.md](verification.md).

Raw native account captures, `.uncede-work/` private evidence, runtime state, credentials, and compiled binaries are not committed. Paths and SHA-256 digests below identify retained local evidence; reproducing native or performance runs requires your own explicitly authorized disposable scope.

The commands below show the recorded workflow. Use fresh output paths when reproducing it. For process-tree CPU sampling, set `GRIST_SERVER_PID` to the stable ancestor PID of your native Grist instance.

## Binaries and workspace checks

| Artifact | Release09 (`before`) SHA-256 | Release10 (`after`) SHA-256 |
| --- | --- | --- |
| `uncede` CLI | `12a6a495207b884879076fd5e6dbf368d37f7288fa7e380e581f651015512667` | `9a3c820185b7b06112753136cc35b372f6e41ec3c17fec1c3bc9e5e16584e821` |
| Standalone `exitcheck` | `c5c529891236194f562263e2e8ec54838dc2d3e7c29b03122db14b165fb36bd5` | `5aa148e6a676820830f4b0549d2f2bc7132df9ba2994e36d1f5dd98d1f97dfea` |

All workspace tests, formatting, strict Clippy, locked release build, and physical standalone checker build passed in `.uncede-work/improvement-01/checks/final-v7.json` (SHA-256 `28975d5cf49507281e2ace243ab3c7fe876d9175ee3e592069fdbf357bd2de18`):

- `114` Rust tests passed (`0` failed), `57` benchmark Python tests passed, `2` performance Python tests passed, plus `native_source_controls.py --self-check`.
- Formatting, strict workspace Clippy, and `cargo build --release --locked --workspace` passed on Rust `1.99.1`.
- Physical standalone checker build `.uncede-work/independent-build-v7/result.json` (SHA-256 `53321886b3212f3175db58f10d0e3190f70c5f22cdac47ea152c86ba30f1e3ac`) compiled `exitcheck` from `12` source files across only `uncede-artifact` and `uncede-check` with `154` dependency packages and standalone lock SHA-256 `7f0cc86ab4221df5373629e73f6b7fb10ce67806fc3a99b172c2bf79bb816cf8`.

Declared MSRV `1.89` remains unverified by the Rust `1.99.1` build. The physical checker build proves source and Cargo dependency separation, not hostile filesystem isolation or cross-machine byte reproducibility.

```sh
cargo fmt --check
cargo test --locked --workspace
cargo clippy --locked --workspace --all-targets -- -D warnings
python3 -m unittest discover -s benchmarks -p 'test_*.py'
python3 -m unittest discover -s tools -p 'test_*.py'
python3 tools/native_source_controls.py --self-check
cargo build --release --locked --workspace
python3 -B tools/build_checker.py --out .uncede-work/independent-build-v7
```

## Native destination, retained source, and offline controls

The destination target is stock native Grist `1.7.23` (`sha256:74c08f783620b4bc4f05abccf1caab45705357c8cef56b6cfd220e481c367e3a`) in a dedicated local owner fixture with unsandboxed native Python, which does not establish production sandbox security. Native checks are recorded in `.uncede-work/improvement-01/checks/native-final-v7.json`.

- **Native destination integration (`native-api-09`).** Passed `112` assertions across `11` newly created documents using synthetic API-shaped observations and the real Grist API (`.uncede-work/native-proof/native-api-09/result.json`, SHA-256 `a2bb99d9dc3953f8004ea965385b765eb4833e219414f226451ea360f18dc243`).
- **Retained native Notion route (`run-06` and `backup-06`).** Reassessed and migrated the original 15-observation native Notion capture (`fd7d7a0700a15d54e59e60dce63774d3e171795ba835e75a935216d2d0790a30`) using the unchanged 17-object `25,252`-byte source trace closure (`.uncede-work/native-notion/account-01/current-06-trace-closure.json`, SHA-256 `ab3250e83b5814c49ae67a0295521a8fddc3a9e63605e75d71d259c5b2c38fd0`) with `0` fresh Notion or LLM requests.
- **Native source controls (`source-controls-05`).** Passed `74` assertions across `10` fresh documents covering five paired cases: `healthy`, `wrong-reference`, `frozen-formula`, `plus-three-formula`, and `display-text-reference` (`.uncede-work/native-notion/account-01/source-controls-05/result.json`, SHA-256 `f782abac9d725e660ed998e3c6db40f3b9091165dbd6267aca35a261032dc547`). Both `uncede` and standalone `exitcheck` agreed on every finding, and probes restored. `display-text-reference` is an explicit structural missing-`Ref:` counterexample (`reference_representation_counterexample`) with no executed edit sequence and zero probe writes; edit controls use the admitted original native source traces.
- **Offline destination restoration (`offline-proof-08-native`).** Passed `34` namespace assertions and `5` host assertions with an actual denied TCP connection in the CLI network namespace, native backup edit `7` to `14`, and customer rename after native `force-reload` (`.uncede-work/offline-proof-08-native/result.json`, SHA-256 `3c5cbd2020bb559afb0ce88ce3e07e0eb17dea3b13b1f9aad8d4f0855bd321be`; `namespace/result.json`, SHA-256 `ad027eb36c57fd2ecc7583d1c9ce0118b81f6414b4a7c9b182a9334fb25f4f7c`). The Grist server stays outside that namespace, fresh native source equivalence is unverified, and no whole-server restart ran here.

```sh
python3 tools/native_integration.py --workspace 4 --cli target/release/uncede --out .uncede-work/native-proof/native-api-09
python3 tools/native_source_controls.py --source-run .uncede-work/native-notion/account-01/run-06 --backup .uncede-work/native-notion/account-01/backup-06 --workspace 4 --cli target/release/uncede --checker .uncede-work/independent-build-v7/workspace/target/release/exitcheck --out .uncede-work/native-notion/account-01/source-controls-05
python3 tools/offline_destination.py --backup .uncede-work/native-notion/account-01/backup-06 --layout .uncede-work/native-notion/account-01/offline-layout.json --workspace 4 --cli target/release/uncede --out .uncede-work/offline-proof-08-native
```

## Frozen development benchmark (`native-hybrid-08`)

The fixed public suite, scorer, and provenance files remain unchanged (`suite.json` `a7837660a230cf9aa9c03a5805fe053c16a154db0dc1f9e8d4729134b831f134`, `score.py` `ea3032348e034fd34193748514ac7e10a23605fbd6b6795bd421c68c72d04790`, `provenance.json` `7c48976e15a5f23156180b696c4e1fcb784a926ecd8bfe7e4f49e0c44af37ac0`). No assertions were weakened.

- **Accepted final score.** `native-hybrid-08` (`summary.json` `9d2fb08aa755d1aee8da39304ef8b83c58c8ff35779339099c9559555744e05d`, `uncede/score.json` `b958b0b6191df037659aaef977b2ec1b476efe4290623b896b646c2431db667b`) passed `27` of `39` protocol cases and `70` of `92` protocol assertions, compared to `21/39` cases and `59/92` assertions in `release09` (`native-hybrid-06`).
- **Newly passed cases.** `D01`, `G06`, `G08`, `R05`, `R07`, and `V01`.
- **Safety and qualification counts.** `0` of `39` native-qualified cases, `0` false matched findings on known broken obligations, and `0` unexpected matched labels.
- **Remaining 12 cases.** `P02`, `P03`, `P04`, and `M05` differ on edit/rename/reassignment findings because native source traces are absent in this hybrid run. `M03` remains unpassed because the benchmark renames the captured target before checking, invalidating captured target identity, so the global edit-probe gate stays closed; the separate stored-`Text` structural control does not fabricate temporal execution. `P05` remains unavailable because full row-allocation permutation is absent despite a partial observation/insertion-order experiment; intermediate `native-hybrid-07` mistakenly credited `P05` and is retained but not accepted final. `G01`, `V02`, `O01`, `A01`, `A02`, and `M08` remain unavailable; exact missing evidence kinds are listed in [verification-release10.json](verification-release10.json).
- **Contract compatibility and baselines.** `G06` retains unsupported-formula edit obligations unresolved, `G08` retains observed multi-target multiplicity with pagination gaps, and `D01` records a transformation manifest with explicit unresolved `source:native_channel_byte_equality`. Reassess affected older inventories against current builds while keeping historical `release09` evidence, contracts, and binaries untouched. `manual-native` (`9/92` assertions) and `csv-frozen` (`4/92` assertions) lack preservation reports, so missing reports are not a fair full-score migration ranking.

```sh
python3 benchmarks/run.py --cli target/release/uncede --workspace 4 --out .uncede-work/benchmark-runs/native-hybrid-08 --systems uncede,manual-native,csv-frozen --execute-disposable
python3 benchmarks/verify.py .uncede-work/benchmark-runs/native-hybrid-08
```

## Performance comparison (`compare-final-01`)

`tools/perf_compare.py` ran `6` excluded profiling trials and `30` measured trials in `15` alternating `before` (`release09`) and `after` (`release10`) pairs, five pairs each at `100`, `1,000`, and `10,000` tasks (`customers = tasks / 5`). Every trial passed complete native row audits and paired standalone `exitcheck` checks outside the timer, with `108` verified phase receipts, `0` timed HTTP errors, and equal native request counts (`119`, `119`, `131`), request bytes, inserted rows, and action shapes across both builds.

| Tasks (Customers) | Before median ms (range) | After median ms (range) | Median reduction | Before / After stdout bytes | Overlapping ranges |
| --- | --- | --- | --- | --- | --- |
| `100` (`20`) | `845.936162` (`815.399609` to `858.190266`) | `831.967681` (`818.900814` to `841.329269`) | `1.651%` | `1,057,441` / `887,640` | Yes |
| `1000` (`200`) | `1313.619102` (`1297.679868` to `1354.730046`) | `1289.346633` (`1269.812101` to `1351.031655`) | `1.848%` | `10,487,107` / `8,791,447` | Yes |
| `10000` (`2000`) | `7032.088483` (`6951.67853` to `7085.454193`) | `6741.426356` (`6618.869847` to `6908.661598`) | `4.133%` | `104,783,713` / `87,829,454` | No |

At `10,000` tasks, compact streaming output reduces stdout bytes by `16.2%`. Both `uncede` and `exitcheck` use borrowed typed JSON serialization into a locked 64 KiB buffer, compact by default, with `--pretty` supported before or after the subcommand; fields, limits, and exit codes remain unchanged, while stdout I/O errors exit `1` and can leave partial stdout.

Scope and limits for `compare-final-01` (`comparison.json` `d579ffcfa7e75122114a6a0e85e2d2b816b90e15a0cf3ff6ff003ed85c5d1def`, `summary.json` `335b239c0f7690fcc7b2f8d5f293d7e1b06566949d8cdce27ba8bfef695d255c`, `validation.json` `98c5c449c12466e7e329ba58d67bff9d9b609195f81c60386675e9e4c667a795`, `limiter-review.json` `c79efc134ec7496f1e651df40c899bdf45e88bee628dc29967a0094574956491`, `receipt-index.json` `1d671962f3e3ed2046f0d3dd0c0340acca32a443b652fd56365abc35b77de0b2`):

- Same host (`13th Gen Intel(R) Core(TM) i7-13620H`, `16` cores, `Linux-7.3.4-arch1-1-x86_64-with-glibc2.44`), warm uncontrolled OS/server caches, fixed `before` then `after` order within each pair.
- Timed region covers synthetic fixture import, shared assessment, and `migrate` (including checking).
- Python controller profiling and 100 ms `/proc` samples do not identify individual Rust instruction hotspots.
- The `after` build also includes reporting fixes, so timings do not isolate serialization changes alone.
- No held-out, external, production, or market ranking is established.

```sh
python3 tools/perf_compare.py --before-cli .uncede-work/releases/local-09/bin/uncede --before-checker .uncede-work/releases/local-09/bin/exitcheck --after-cli .uncede-work/releases/local-10/bin/uncede --after-checker .uncede-work/releases/local-10/bin/exitcheck --workspace 5 --server-pid "$GRIST_SERVER_PID" --sizes 100,1000,10000 --repetitions 5 --target-build-id sha256:74c08f783620b4bc4f05abccf1caab45705357c8cef56b6cfd220e481c367e3a --out .uncede-work/performance/compare-final-01
python3 tools/perf_compare.py --summarize .uncede-work/performance/compare-final-01 --limiter-review .uncede-work/performance/compare-final-01/limiter-review.json
```

## Read-only reviews and remaining limits

Separate read-only Standards and Spec reviews against baseline `b5829c71f3cf131edf15a245b6b925987c11456b` each reported one `P2` defect: `G08` incomplete property-page pagination produced a gap before inventorying observed multi-target relation multiplicity. The fix in [crates/check/src/source.rs](../crates/check/src/source.rs) (`48bcbc87a45b27a62f9cbc64f2861385e72e876688ce848fcbda62729f4a4d40`) and [crates/check/tests/checking.rs](../crates/check/tests/checking.rs) (`e7388966d21a7ff4cdb2b82d1cc4972eb5967ed03ff340ea98116d5db0903280`) retains distinct schema-bound members observed within an actual response together with contributing receipt IDs, unresolved value, and pagination gap without unioning unrelated single-target observations. Reviewers did not run native controls or performance trials; root verified the final diff and full test suite (`.uncede-work/improvement-01/review/resolution.json`, SHA-256 `1c51ea060889214269ce8f0ee22e1734ac0580c24e2681086796b1240d9dbb89`).

Remaining limits match [verification-release10.json](verification-release10.json):

- Only the bounded integer-doubling formula family with signed 32-bit inputs is supported.
- Sharing reconstruction, rich page content, and multi-target relation translation remain out of scope.
- Capture is not an atomic workspace snapshot; missing evidence remains unresolved.
- Creation recovery requires its disclosed exclusive-owner premise.
- Large backups near the 512 MiB bound, the research campaign, and a loss-witness library remain unverified.
- Declared Rust `1.89` minimum is not verified by this Rust `1.99.1` run.
