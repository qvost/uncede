# Uncede

Uncede moves a selected Notion database scope into self-hosted Grist, keeps the original source evidence, and checks declared behavior independently. It is a local-first Rust CLI from Shaligram Labs.

The migration runtime uses fixed translation rules and has no LLM dependency. It handles capture, direct translation, a SQLite recovery journal, native Grist backup and restoration, and independent checking.

## What the bounded route supports

The first route supports plain text titles and rich text, numbers, checkboxes, relations with at most one observed target, and exact integer doubling with signed 32-bit inputs. Formula outputs use Grist's native `Numeric` column type. Unsupported properties, multi-target relations, and general formulas remain blocked or explicitly disclosed.

## Current status and historical evidence

`release10` builds on the retained `release09` baseline with verified checker reporting fixes, compact streaming JSON output, and updated native/benchmark evidence. Both [release10 verification](docs/verification-release10.md) and its machine record [verification-release10.json](docs/verification-release10.json) cover the current accepted evidence, while [historical release09 verification](docs/verification.md) keeps the earlier `release09` record intact. Do not attribute `release09` results to current builds or claim general Notion compatibility or rankings.

- **Workspace checks and standalone checker.** `114` Rust tests, `57` benchmark Python tests, `2` performance Python tests, formatting, strict workspace Clippy, and the locked release build passed on Rust `1.99.1`. The physical standalone checker `exitcheck` built from only `uncede-artifact` and `uncede-check` (`12` source files, `154` dependency packages).
- **Native destination and retained source controls.** `native-api-09` passed `112` assertions across `11` fresh documents on stock Grist `1.7.23` from synthetic source observations. `source-controls-05` passed `74` assertions across `10` fresh documents covering five paired cases (`healthy`, `wrong-reference`, `frozen-formula`, `plus-three-formula`, and `display-text-reference`) against the retained 15-observation native Notion capture and unchanged 17-object trace closure with zero fresh Notion or LLM requests. Both `uncede` and standalone `exitcheck` agreed, and probes restored. `display-text-reference` is an explicit structural missing-`Ref:` disproof with no executed edit sequence and zero probe writes.
- **Offline restoration and frozen benchmark.** `offline-proof-08-native` passed `34` namespace assertions and `5` host assertions with an actual denied external TCP connection and native `force-reload` outside the CLI namespace, leaving fresh native source equivalence unverified and without a server restart. Frozen benchmark `native-hybrid-08` passed `27` of `39` protocol cases and `70` of `92` assertions, up from `21/39` and `59/92` in `release09`, with `D01`, `G06`, `G08`, `R05`, `R07`, and `V01` newly passing, `0` native-qualified cases, `0` false matched findings on known broken obligations, and `12` remaining unpassed or unavailable cases.
- **Same-host alternating performance.** `compare-final-01` compared immutable `release09` and `release10` binaries across `6` excluded profiles and `30` measured trials in `15` alternating before/after pairs, five pairs each at `100`, `1,000`, and `10,000` tasks. All `36` native row audits and paired `exitcheck` runs passed with `0` timed HTTP errors and equal native request counts (`119`, `119`, `131`). Median elapsed times moved from `845.94 ms` to `831.97 ms` (`-1.651%`, overlapping ranges), `1313.62 ms` to `1289.35 ms` (`-1.848%`, overlapping ranges), and `7032.09 ms` to `6741.43 ms` (`-4.133%`), with `16.2%` smaller stdout at `10,000` tasks. Because `release10` also includes reporting fixes and runs share warm uncontrolled caches on one host, this does not isolate serialization alone or establish a market ranking.
- **Checker reporting and contract digests.** Fixes for unsupported-formula edit obligations (`G06`), multi-target relation inventory (`G08`), and transformed-observation byte-equality disclosure (`D01`) change regenerated `BehaviorContract` digests for captures with those features. Reassess affected older captures before checking with current builds rather than reusing prior contracts, and keep historical `release09` evidence, contracts, and binaries untouched.

## Build and try a synthetic fixture

The declared minimum Rust version in `Cargo.toml` is `1.89`, though `release09` and `release10` builds used Rust `1.99.1` and `1.89` has not been independently exercised.

```sh
cargo build --release --locked --workspace

target/release/uncede capture import \
    crates/capture/tests/fixtures/customers-tasks/capture.json \
    --out captures/demo

target/release/uncede inspect --capture captures/demo

target/release/uncede assess \
    --capture captures/demo --out runs/demo
```

`capture import` seals a reproducible fixture while keeping its synthetic provenance. `assess` reads that sealed capture and writes a frozen behavior contract and direct migration plan into the run directory. Use the exact same compiled executable for `assess` and `migrate`, because migration plans bind to the exact compiler build. Unsupported formulas block migration unless you pass `--materialize-unsupported-formulas` to `assess`, which discloses those outputs as frozen values with no recalculation claim.

Before running `migrate`, set up destination credentials and isolation:

- Pass `GRIST_API_KEY` through the process environment, never in command arguments or saved files. Use `--token-env` if you need a different environment variable name.
- Point `--grist-url` at your self-hosted Grist server and choose a dedicated `--workspace` restricted to that credential's owner. Non-loopback destinations require HTTPS.
- Keep each newly created destination document under exclusive control until migration or recovery finishes. No person or process may copy its run marker to another document or reassign its recovery alias. Uncede checks effective owner access, but access checks cannot prove exclusive control because aliases and markers are mutable metadata rather than server idempotency keys.

```sh
target/release/uncede migrate \
    --run runs/demo --grist-url http://127.0.0.1:8484 --workspace 1

target/release/uncede check --run runs/demo
```

`migrate` creates a new private Grist document, writes the mapped schema and rows, and runs the independent checker.

Exit codes follow the outcome:

- `0` means complete success, or a `checked` verdict from `migrate` or `check`.
- `2` means `partial` from `check` or `migrate`, or an incomplete `notion probe` session. Missing native source traces leave edit obligations unresolved even when captured values match.
- `3` means `assess` blocked the migration before destination writes.
- `1` means an operational, artifact, or restoration error.

### JSON output and compatibility

Both `uncede` and standalone `exitcheck` emit compact single-line JSON terminated by a newline on `stdout` by default. Pass the global `--pretty` flag before or after the subcommand, for example `uncede --pretty inspect --capture captures/demo` or `exitcheck --pretty ...`, to emit indented JSON instead.

- **Key order and whitespace.** Both binaries serialize typed output structures directly rather than sorted JSON map objects, so object keys follow struct field declaration order and default compact output omits extra whitespace. Parse JSON rather than matching raw whitespace or key ordering.
- **Partial streaming output on failure.** `stdout` is streamed through a 64 KiB buffer without building the full output string in memory. An I/O, flush, or serialization error can leave partial output on `stdout` before writing an error to `stderr` and exiting with code `1`. Check the exit code before parsing `stdout`.
- **Persisted digests unchanged.** Compact output and `--pretty` affect `stdout` only. Content-addressed objects under `objects/` and `.ref` files keep their existing serialization and SHA-256 digests unchanged.

## Run against a disposable Notion fixture

To test with live Notion data, create an empty Notion test page and connect a test integration with read, insert, and update content permissions. Pass `NOTION_TOKEN` through the process environment and keep tokens out of command arguments and saved files.

```sh
target/release/uncede notion setup \
    --parent-page '<empty Notion test page URL>' \
    --out fixtures/native --exclusive-disposable

target/release/uncede capture notion \
    --fixture fixtures/native --out captures/native

target/release/uncede assess \
    --capture captures/native --out runs/native

target/release/uncede notion probe \
    --fixture fixtures/native --capture captures/native \
    --run runs/native --exclusive-disposable
```

`notion setup` requires `--exclusive-disposable` to authorize creating disposable test data under that empty page. It builds two Customers named `Acme` with distinct identities, one Task linked to the second customer, and a native doubling formula, then prints the database, data source, and record IDs returned by Notion. `notion probe` also requires `--exclusive-disposable`. It executes the frozen edit steps on that exact collector-created fixture and verifies that the original fields were restored before admitting source traces. Source probes contain no evaluator or expected answers. See [native Notion fixture operations](tools/README-notion.md).

For an existing Notion scope, run bounded read-only capture with `capture notion --scope scope.json --out captures/team`, where `scope.json` defines `instance` and a `data_sources` array of explicit IDs.

Ordinary `check` is read-only. To run destination edit probes, grant write access only to a separate, existing, owner-restricted Grist copy whose contents match the candidate:

```sh
target/release/uncede check --run runs/native \
    --source-trace '<retained trace digest or reference>' \
    --probe-copy '<disposable Grist document ID>'
```

Repeat `--source-trace` for each applicable source trace. Destination-only observations without admitted source traces remain distinct from verified source equivalence.

## Back up and restore

```sh
target/release/uncede backup --run runs/demo --out backups/demo

target/release/uncede restore \
    --backup backups/demo --out runs/restored \
    --grist-url http://127.0.0.1:8484 --workspace 1

target/release/uncede check --run runs/restored
```

The portable backup directory holds `document.grist` and the evidence bound by its manifest. It excludes the SQLite recovery journal, unreferenced objects, and separate checker reports. Keep checker reports separately when retaining an audit record.

`restore` imports the `.grist` file into a new private document with a fresh journal. It needs only the backup directory and destination Grist access, with neither Notion nor an LLM. A successful import is not a preservation verdict, since later owner edits can legitimately differ from the historical capture.

## Exact current limits

- **Narrow schema and formula scope.** The first route translates plain text titles and rich text, numbers, checkboxes, single-target relations, and `prop("...") * 2` on signed 32-bit integers into Grist `Numeric` outputs. General Notion formulas, page bodies, rich text formatting, multi-target relations, source sharing, and arbitrary workspaces stay outside this route.
- **Non-atomic source capture.** Capture uses bounded reads rather than an atomic workspace snapshot. Missing observations and detected drift stay unresolved or blocked.
- **Conditional creation recovery.** When a create response is lost, recovery can reconcile the original document through its durable alias and bound run marker by checking primary identity, scope, private access, pristine schema and data, and native history. Because aliases and markers are mutable metadata, this relies on exclusive control of the destination. If the primary ID was never received, a copied marker and reassigned alias can make a pristine replacement indistinguishable from the original.
- **Safe stops on ambiguity.** Missing or conflicting identity evidence stops recovery without another create request. Ambiguous backup imports and older journals without a creation claim also stop.
- **Size and request bounds.** Portable backups are capped at 512 MiB, and behavior near that limit is unverified. Destination action bundles contain at most 10,000 rows and 1 MiB of serialized JSON. Migration splits larger bundles deterministically and re-checks each serialized request before sending. Oversized individual rows or schemas stop before destination requests, and source pagination does not set destination batch sizes.

## Crates and verification links

The workspace contains five crates:

- `artifact` defines shared evidence envelopes.
- `capture` retains bounded source observations.
- `migrate` translates directly into Grist and recovers writes.
- `check` interprets source evidence independently and owns preservation findings.
- `cli` connects the modules.

The checker has no capture or migration dependency and builds from only `crates/artifact` and `crates/check`. See [standalone checker build](tools/README-checker.md).

Focused scripts in `tools/` and `benchmarks/` target explicitly designated disposable resources:

- [Release10 verification](docs/verification-release10.md) and [verification-release10.json](docs/verification-release10.json) record the accepted `release10` evidence and remaining limits.
- [Historical release09 verification](docs/verification.md) retains the `release09` baseline evidence untouched.
- [Native Grist integration](tools/README-native.md) exercises edits, discarded responses, concurrent edits, and portable restoration.
- [Native source controls](tools/README-source-controls.md) run five paired destination controls (`healthy`, `wrong-reference`, `frozen-formula`, `plus-three-formula`, and `display-text-reference`) against retained Notion traces.
- [CLI network denial](tools/README-offline.md) tests restoration and editing with no external route in the CLI process tree.
- [Adversarial benchmarks](benchmarks/README.md) retain fixed denominators, baseline outputs, and raw evidence.
- [Performance measurements](tools/README-perf.md) cover `perf_route.py` recipe comparisons and `perf_compare.py` alternating `before`/`after` build comparisons, enforcing equal work, excluded profiling, repeated runs, and full native audits.

Design references and domain definitions live in [architecture](docs/architecture.md), [type sketch](docs/type-sketch.md), [rationale](docs/rationale.md), [GLOSSARY.md](GLOSSARY.md), and [architecture review evidence](docs/review-evidence.md). Their proposed interfaces are design sketches rather than the CLI reference.
