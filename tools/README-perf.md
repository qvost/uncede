# Native route performance measurement

`perf_route.py` compares the complete local route with an automated native mapping recipe. Both systems receive identical raw synthetic source observations. Both pay for capture import, the same assessment, native reconstruction, and the same independent CLI checking implementation. This recipe comparison remains distinct from `perf_compare.py`, which alternates two immutable `uncede` builds without recipe trials or historical timings.

The baseline independently reads raw fixture bodies, allocates reverse identity mappings, writes native references, and uses the reviewed Numeric formula `$Estimate * 2`. It follows the mechanism inspected in `benchmarks/support.py`. It does not read Uncede's mapping plan or formula evaluator. It uses the plan digest only as an opaque required candidate-envelope field.

The baseline is executable automation of a reviewed recipe. Its elapsed time does not measure a person's migration or repair time.

The recipe creates both table schemas in one native action bundle, then writes each populated table with one `BulkAddRecord`. This default covers the supported maximum of `10000` tasks and `2000` customers. Every HTTP request body is capped at `64 MiB` before transmission. Source receipt pages remain limited to `100` rows. Source pagination does not set the destination write size.

Uncede performs additional work for durable recovery, conditional reference updates, and destination state verification. The recipe measures a competent complete run without interrupted writes. Its timing does not imply equivalent recovery guarantees. Both routes still receive the same inputs and must pass the same independent checking and complete output audit.

## Run a bounded diagnostic

Build `target/release/uncede` and `target/release/exitcheck` first. Supply `GRIST_URL` and `GRIST_API_KEY` through a runtime wrapper, then run:

```sh
python3 tools/perf_route.py --workspace 5 --sizes 100 --repetitions 1
```

The workspace must be explicitly designated, disposable, and restricted to the current owner. This development session designates workspace `5` for benchmarks. Use another workspace only when separately authorized.

One repetition runs an excluded profiling pair. The script records cProfile data, child process CPU, controller CPU, request counts, response bytes, action counts, row counts, errors, and native output checks. `--server-pid` accepts the public PID of the native server's stable ancestor and samples its descendants through `/proc`. The script reads process statistics and names, never process environments or command lines.

The native server must already run. The script starts no global development server. Its accounting proxies bind process-owned ephemeral loopback ports, allow only the selected workspace and their own newly created documents, and close on exit. Runtime credentials do not appear in arguments or retained artifacts.

## Workloads and timing

The available sizes contain `100`, `1000`, or `10000` tasks and one customer per five tasks. Source query receipts contain at most `100` records. Every record has a unique stable identity. Duplicate customer names test whether references depend on identities. Formula operands and observed results are exact integers.

Text and title values use complete native API plain text objects. A fixture with omitted rich text types does not qualify as a successful measurement. Failed diagnostics stay retained and excluded.

The timed region includes fixture import, shared assessment, native reconstruction, and one evaluation through the same Uncede checking implementation. Uncede's migration command includes checking. The recipe calls the same CLI's `check` command after reconstruction. The baseline also pays the shared assessment cost, although it does not consume the resulting translation plan. Subphase times expose that shared cost.

Input generation, final all-row output auditing, standalone `exitcheck` verification, and document closure occur outside the timed region. All-row auditing reads actual native records, resolves every reference through each candidate's mapping, checks every captured scalar and formula result, and checks native reference and Numeric formula types. The independent checker must match every required captured-read obligation and produce no changed finding. Missing native source traces and source sharing evidence remain unresolved.

The accounting proxy retains hashes and byte counts for every HTTP response. Small action receipts remain readable. Large repeated read responses use hashes to avoid retaining quadratic response copies. The separate final audit retains complete native table observations.

Command receipts retain full checker output once. Compact phase records refer to those receipts by hash and retain the exact executable hash. The harness checks the executable before and after every command and stops if a rebuild changes it during a run. Both routes pay these verification costs inside the full route timer.

## Alternate repeated runs

At least five measured repetitions per system and size are required for a performance summary:

```sh
python3 tools/perf_route.py --workspace 5 --sizes 100,1000,10000 --repetitions 5
```

Each size first runs an excluded profiling pair. Measured trials alternate Uncede, recipe, Uncede, recipe until each side has five repetitions. Each trial creates a fresh local run and a fresh native document. Shared server and operating system caches remain uncontrolled and are disclosed. The workflow retains its own native documents and closes each through the documented native `force-reload` route after checking. It never deletes or closes unrelated documents.

The script stops after a failed pair or insufficient free disk. `--min-free-gib` defaults to `1.5`. Journal bytes and retained artifact bytes are recorded. Large workloads can expose repeated full-state recovery observations and substantial journal growth. They do not justify ignoring disk limits or weakening correctness checks.

## Review profiling before publishing numbers

No median or range appears in `summary.json` until every size has five successful measured repetitions and a reviewed actual limiter. Raw diagnostic timing artifacts remain available for analysis.

The review JSON maps each task count to its excluded profile result hashes, a concrete observed limiter, and `tuned: true`. For example:

```json
{
  "100": {
    "profiles": {
      "100/profile/0-uncede/result.json": "<SHA-256 of that result file>",
      "100/profile/0-native-mapped-recipe/result.json": "<SHA-256 of that result file>"
    },
    "limiter": "<Measured bottleneck, supported by the profile, CPU samples, and native request accounting>",
    "tuned": true
  }
}
```

Then summarize without contacting Grist:

```sh
python3 tools/perf_route.py --summarize .uncede-work/performance/RUN --limiter-review .uncede-work/performance/REVIEW.json
```

The summary reports each system's median and range in milliseconds. It makes no speedup, held-out, or ranking claim. A profiler's time is never included among measured repetitions. A busy controller, missing server CPU attribution, different output, non-success response, untuned configuration, or unresolved limiter makes the comparison inconclusive.

The executable hashes, input hashes, fixed recipe identifier, source text, native work counts, error counts, checker findings, actual table audits, and created document IDs remain in the private performance directory. These records support a bounded local measurement. They do not establish that Uncede is first in any market or benchmark.

## Before/after build comparison with `perf_compare.py`

`tools/perf_compare.py` compares two immutable `uncede` CLI and `exitcheck` pairs, `before` and `after`, on the same native deployment and workspace. It keeps `perf_route.py` recipe comparisons separate: no historical timings and no `native-mapped-recipe` trials enter `perf_compare.py`.

Each side keeps its own paired `exitcheck` executable. Supply `GRIST_URL` and `GRIST_API_KEY` through the runtime environment, pass `--target-build-id` for the independently inspected native deployment, and write to a fresh `--out` directory:

```sh
python3 tools/perf_compare.py \
  --before-cli '<path/to/before/uncede>' \
  --before-checker '<path/to/before/exitcheck>' \
  --after-cli target/release/uncede \
  --after-checker target/release/exitcheck \
  --workspace 5 \
  --target-build-id '<immutable native deployment ID>' \
  --out .uncede-work/performance/COMPARE
```

By default, `--sizes` is `100,1000,10000` with `tasks / 5` customers, and `--repetitions` is `5` (`1` runs an excluded profiling diagnostic only). Optional `--server-pid`, `--timeout` (default `1800`), and `--min-free-gib` (default `1.5`) behave as in `perf_route.py`. For each size, the script runs an excluded `before` then `after` profiling pair, then alternates five measured `before`/`after` pairs. Every trial uses a fresh run directory and fresh native document, checks executable hashes before and after each command, runs the full timed route (`capture import`, `assess`, `migrate`) through the accounting proxy, performs the outside-timer all-row native output audit and paired standalone `exitcheck` run, and closes its created documents via native `force-reload`. Any failed trial stops execution.

`comparison.json` records `--target-build-id`, resolved `--before-cli`, `--before-checker`, `--after-cli`, and `--after-checker` paths and SHA-256 digests, `--workspace`, harness hashes, `platform`, `cores`, `load_average`, and host resource metadata (`cpu_models`, `python`, `memory`, `storage_bytes`, and `RLIMIT_CPU`/`RLIMIT_AS`/`RLIMIT_NOFILE`/`RLIMIT_FSIZE`).

Create a limiter review JSON mapping each size to its excluded profile result hashes (`before/<size>/profile/0-uncede/result.json` and `after/<size>/profile/0-uncede/result.json`), a measured `limiter`, and `"tuned": true`, then summarize offline:

```sh
python3 tools/perf_compare.py \
  --summarize .uncede-work/performance/COMPARE \
  --limiter-review .uncede-work/performance/REVIEW.json
```

`--summarize` writes `summary.json` without contacting Grist. It emits `status: "inconclusive"` with exit code `2` and empty `measurements` until every size has five alternating successful measured pairs, matching trial and executable digests, zero timed HTTP errors, and a matching limiter review. When `status` is `"measured"` with exit code `0`, `summary.json` records `runs`, `median_ms`, `range_ms`, `median_child_cpu_seconds`, `median_stdout_bytes`, `timed_http_errors`, and `timed_requests` per `<size>/<system>`.

For `release10`, `compare-final-01` compared the immutable `release09` and `release10` binaries across `6` excluded profiles and `30` measured trials (`36` full native row audits, `36` paired `exitcheck` runs, `108` verified phase receipts, `0` timed HTTP errors, and equal native request counts `119`, `119`, `131`). See [release10 verification](../docs/verification-release10.md) and [verification-release10.json](../docs/verification-release10.json) for exact medians, ranges, and limits. Because `release10` includes reporting fixes alongside compact buffered JSON stdout, runs share warm uncontrolled caches on one host, and small-size ranges overlap, these measurements do not isolate serialization alone or establish a held-out, external, or market ranking.
