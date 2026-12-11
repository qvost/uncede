# Migration batching at 10,000 tasks

On 2026-12-11, five alternating before/after pairs completed with 10,000 Tasks and 2,000 Customers per run. Median total time fell by 228.5 ms, or 3.1%. Timed HTTP requests fell by 37.4%. The overall route still takes about 7.1 seconds.

| Measurement | Before | After |
| --- | ---: | ---: |
| Median complete route, ms | 7,354.151 | 7,125.622 |
| Complete route range, ms | 6,549.160 to 8,327.222 | 6,609.963 to 7,780.509 |
| Median migration and embedded check command, ms | 5,264.458 | 4,694.527 |
| Timed HTTP requests per run | 123 | 77 |
| Median CLI child CPU, ms | 3,465.236 | 3,471.671 |
| Journal bytes per run | 15,409,152 | 29,401,088 |

The timing ranges overlap and the third pair regressed. These measurements support a lower median in this campaign, not a consistent improvement on every run. The larger journal retains both durable batch state and compatible effect state.

## What changed

The compared release binaries came from the same 39-file source transfer. Only `crates/migrate/src/journal.rs`, `grist.rs`, and `protocol_tests.rs` differ between them. The standalone checker binary is identical on both sides.

Migration groups ordered actions into requests capped at 1 MiB. It writes the batch intent before transmission, binds the native receipt to one aggregate state transition, and completes all batch members in one SQLite transaction. Recovery either retries the exact unchanged request or reconciles the complete observed result. Partial or conflicting results stop recovery. Conditional reference patches retain separate observation boundaries.

Both builds include the earlier contract comparison and evaluation storage optimizations. This comparison measures the additional batching change.

## Five measured pairs

| Pair | Before, ms | After, ms |
| --- | ---: | ---: |
| 1 | 7,247.855 | 7,135.965 |
| 2 | 7,354.151 | 7,125.622 |
| 3 | 6,549.160 | 7,780.509 |
| 4 | 8,327.222 | 6,609.963 |
| 5 | 7,547.557 | 6,878.504 |

Each run inserted 12,000 rows with zero timed HTTP errors and passed the complete native output audit. All 68,005 required captured-read obligations matched. Another 30,002 obligations remained unresolved because synthetic source data cannot establish native source edits or sharing behavior. Both the embedded and standalone checkers returned the expected `partial` verdict with exit code 2. Passing this campaign does not mean every preservation obligation was checked.

## Method and limits

The timer covers fixture import, assessment, native migration with embedded checking, and the controller's command verification and report handling. Input generation, the final all-row native audit, the separate standalone checker, and document closure occur outside the timer. Backup and restoration are not measured here. Subphase medians are computed independently and do not sum to the overall median.

`tools/perf_compare.py` ran one excluded profiling pair followed by five measured alternating pairs. All 12 trials passed their audits. Every trial used a fresh local run and native document. Both sides used the same host, deployment, workspace, source input, request limits, and durability checks. Operating system and server caches were warm and uncontrolled.

The host was an Intel Core i7-13620H with 16 logical CPUs and about 16 GB RAM, running Arch Linux. The destination was pinned Grist 1.7.23 with deployment digest `sha256:74c08f783620b4bc4f05abccf1caab45705357c8cef56b6cfd220e481c367e3a`. Its disposable fixture used trusted formulas with Python sandboxing disabled. This campaign does not establish production sandbox security.

The controller profiles mainly show time spent waiting for CLI and native HTTP work. CLI child CPU remained about 3.47 seconds per run. Native process samples cover CPU at 100 ms intervals and miss some short-lived work. These profiles do not identify Rust instruction hotspots. Further optimization needs measurements of capture, contract processing, checking, and native engine work.

The [machine-readable results](migration-batching.json) contain every measured timing, executable digest, input digest, and trial result digest. Raw captures, native document IDs, command receipts, binaries, and runtime state remain local. Digests identify retained bytes; they do not authenticate the source or replace unavailable raw evidence.

## Reproduction

Build and retain separate before/after release CLI and standalone checker binaries. Use an authorized disposable owner-only Grist workspace. Follow the [performance guide](../../tools/README-perf.md) for runtime credentials and native deployment identification, then run:

```sh
python3 tools/perf_compare.py \
  --before-cli '<before/uncede>' \
  --before-checker '<before/exitcheck>' \
  --after-cli '<after/uncede>' \
  --after-checker '<after/exitcheck>' \
  --workspace '<disposable workspace ID>' \
  --target-build-id '<immutable Grist deployment ID>' \
  --sizes 10000 --repetitions 5 \
  --out .uncede-work/performance/batch-comparison
```

Review the excluded profiles and native request accounting before running the documented offline summary step. Historical timings are not inputs to this comparison.
