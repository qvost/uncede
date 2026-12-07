# Uncede

Uncede moves a selected Notion database scope into self-hosted Grist, keeps the original source evidence, and checks declared behavior independently. It is a local-first Rust CLI from Shaligram Labs.

The migration runtime uses fixed translation rules and has no LLM dependency. It handles capture, direct translation, a SQLite recovery journal, native Grist backup and restoration, and independent checking.

## What the bounded route supports

The first route supports plain text titles and rich text, numbers, checkboxes, relations with at most one observed target, and exact integer doubling (`prop("...") * 2`) with signed 32-bit inputs. Formula outputs use Grist's native `Numeric` column type. `null`, missing, or out-of-domain operands in the doubling formula fail the integer-domain check (`Omitted` and blocked when required unless `--materialize-unsupported-formulas` is passed, and `Unresolved` for `EditTrace` obligations). Unsupported properties, multi-target relations, and general formulas remain blocked or explicitly disclosed.

## Current status and historical evidence

`release11` builds over baseline commit `ba7b1703894feee075444059a3f7f5b484922a50`, with verified operational controls, standalone native checking, and full frozen benchmark protocol coverage. All `205` files pinned in `.uncede-work/completion-11/review-snapshot-02.json` stayed unchanged during final builds and benchmark runs, and only documentation changed afterward. Both [release11 verification](docs/verification-release11.md) and its machine record [verification-release11.json](docs/verification-release11.json) cover the current accepted evidence, while [historical release10 verification](docs/verification-release10.md), [verification-release10.json](docs/verification-release10.json), and [historical release09 verification](docs/verification.md) keep earlier records intact. Do not attribute prior `release09` or `release10` results (including `release10` `compare-final-01` timings) to `release11`, or claim general Notion compatibility or comparative rankings.

- **Workspace checks and standalone checker.** `126` Rust tests, `3` restart-tool Python tests, strict workspace Clippy, and `cargo fmt --check` passed on the frozen Rust snapshot before the six Python-only review fixes. After the review fixes, `120` benchmark Python tests (with an existing disclosed SQLite `ResourceWarning`), `cargo fmt --check`, and `git diff --check` passed. The physical standalone checker `exitcheck` compiled from `18` source files across only `uncede-artifact` and `uncede-check` (`154` dependency packages) on `rustc 1.99.1`, alongside release binaries for `uncede` and `uncede-check` examples `validate_inventory` and `stale_probe`.
- **Standalone native fixture verification.** Fresh `exitcheck` checked a retained native Customers and Tasks fixture (`checked` verdict, `22` required matched obligations, `candidate_unchanged: true`, `probe_tables_restored: true`, `source_api_access: false`, formula results `[14, -14, 0, -4294967296, 4294967294]`). Its `324` indexed files already include the `225`-object (`154,951`-byte, `608`-edge) destination CAS closure.
- **Frozen development benchmark (`completion11-01`).** Uncede passed `39 of 39` protocol cases and `92 of 92` assertions, up from the historical `release10` score of `27 of 39` cases and `70 of 92` assertions (`P02`, `P03`, `P04`, `P05`, `G01`, `V02`, `O01`, `A01`, `A02`, `M03`, `M05`, and `M08` now pass the frozen protocol). Finding protocol metrics reached `6 of 6` broken behavior detection, `8 of 8` positive match recall, `14 of 14` truthful unresolved, `0` false preservation, `0` unsupported matches, `0` false changed labels, and `0` unexpected matched labels. All three benchmark systems remain `hybrid` with `0 of 39` native-qualified cases. Uncede alone received a retained native source subset (`34` source CAS objects, `3` declared traces, `"South renamed"`, `0` live Notion requests; `1,883` separate observer requests across four native pairs with `0` HTTP errors); `manual-native` (`0 of 39` cases, `9 of 92` assertions) and `csv-frozen` (`0 of 39` cases, `4 of 92` assertions) perform native migration steps without preservation reports, so their unavailable report metrics are not measured silent loss or proof of absent native behavior.
- **Operational controls and verified cleanup.** `O01` ran last after native, stale, and clean offline restore controls, proving full managed backend process-group restart (`29` old backend identities exited, old listener refused `errno 111`, new distinct supervisor and listener, `9` equal native paths, `34 of 34` assertions, worker and CLI IP-isolated; host Grist and controller stayed outside that namespace, and the disposable Grist fixture ran trusted formulas with its Python sandbox disabled). `O02` ran clean offline restore hiding the original project and journal with denied external TCP (`errno 101`). Verified lifecycle cleanup (`cleanup-01`) then stopped all `8` managed process identities, confirmed connection refusal (`errno 111`), removed the managed Grist route with zero retained application servers (no fixture server URL remains running), kept the shared TLS proxy live, and left native state plus all `8,681` indexed main and standalone files and final artifact digests unchanged.
- **No new performance trial.** `release11` ran no new performance comparison; `compare-final-01` remains historical in [release10 verification](docs/verification-release10.md).

## Build and try a synthetic fixture

The declared minimum Rust version in `Cargo.toml` is `1.89`, though `release09`, `release10`, and `release11` builds used Rust `1.99.1` and `1.89` has not been independently exercised.

```sh
cargo build --release --locked --workspace

target/release/uncede capture import \
    crates/capture/tests/fixtures/customers-tasks/capture.json \
    --out captures/demo

target/release/uncede inspect --capture captures/demo

target/release/uncede assess \
    --capture captures/demo --out runs/demo \
    --destination-row-order source-id
```

`capture import` seals a reproducible fixture while keeping its synthetic provenance. `assess` reads that sealed capture and writes a frozen behavior contract and direct migration plan into the run directory. Use the exact same compiled executable for `assess` and `migrate`, because migration plans bind to the exact compiler build. Optional `--reference-rename <TEXT>` binds a literal customer rename input (1 to 256 characters, at most 1024 bytes, no control characters) into `ContractInputs`, and `--destination-row-order <source-id|reverse-source-id>` (default `source-id`) binds deterministic destination row allocation into the `Plan` verified by `load_plan`. Unsupported formulas and `null` or out-of-domain operands in `prop("...") * 2` block migration when required unless you pass `--materialize-unsupported-formulas` to `assess`, which discloses those outputs as frozen values (`Numeric` for `null` or numeric results) with no recalculation claim and keeps edit-trace obligations `Unresolved`.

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

Repeat `--source-trace` for each applicable source trace. Destination-only observations without admitted source traces remain distinct from verified source equivalence. When a relation column uses stored `Text` instead of a native `Ref:` target on a completely corresponding source relation, checking reports `Changed` and, when a matching `--probe-copy` rename admission is supplied, executes a bounded counterexample rename and restore that still cannot yield `Matched`. If the disposable copy mutates externally after session authorization, `evaluate` rejects the stale probe with zero probe writes and marks the finding `Unresolved`. Restoring the copy never counts as a fresh positive evaluation.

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

- **Narrow schema and formula scope.** The first route translates plain text titles and rich text, numbers, checkboxes, single-target relations, and `prop("...") * 2` on signed 32-bit integers into Grist `Numeric` outputs. `null` or out-of-domain operands fail the integer-domain check (`Omitted` and blocked when required unless explicitly materialized, and `Unresolved` for edit-trace obligations). General Notion formulas, page bodies, rich text formatting, multi-target relations, source sharing, and arbitrary workspaces stay outside this route.
- **Non-atomic source capture.** Capture uses bounded reads rather than an atomic workspace snapshot. Missing observations and detected drift stay unresolved or blocked.
- **Conditional creation recovery.** When a create response is lost, recovery can reconcile the original document through its durable alias and bound run marker by checking primary identity, scope, private access, pristine schema and data, and native history. Because aliases and markers are mutable metadata, this relies on exclusive control of the destination. If the primary ID was never received, a copied marker and reassigned alias can make a pristine replacement indistinguishable from the original.
- **Safe stops on ambiguity.** Missing or conflicting identity evidence stops recovery without another create request. Ambiguous backup imports and older journals without a creation claim also stop.
- **Size and request bounds.** Portable backups are capped at 512 MiB, and behavior near that limit is unverified. Destination action bundles contain at most 10,000 rows and 1 MiB of serialized JSON. Migration splits larger bundles deterministically and re-checks each serialized request before sending. Oversized individual rows or schemas stop before destination requests, and source pagination does not set destination batch sizes.
- **Saved finding boundary.** `validate_finding_inventory` (exercised by the `validate_inventory` example) checks 1-to-1 obligation identifier coverage only. Saved labels cannot mint or deserialize an `EvaluatedCandidate` verdict.

## Crates and verification links

The workspace contains five crates:

- `artifact` defines shared evidence envelopes.
- `capture` retains bounded source observations.
- [migrate](crates/migrate/README.md) translates directly into Grist and recovers writes.
- [check](crates/check/README.md) interprets source evidence independently and owns preservation findings.
- `cli` connects the modules.

The checker has no capture or migration dependency and builds from only `crates/artifact` and `crates/check`. See [standalone checker build](tools/README-checker.md).

Focused scripts in `tools/` and `benchmarks/` target explicitly designated disposable resources:

- [Release11 verification](docs/verification-release11.md) and [verification-release11.json](docs/verification-release11.json) record the accepted `release11` evidence, completed runtime cleanup, and remaining limits.
- [Historical release10 verification](docs/verification-release10.md) and [verification-release10.json](docs/verification-release10.json) retain the `release10` record and historical `compare-final-01` timings untouched.
- [Historical release09 verification](docs/verification.md) retains the `release09` baseline evidence untouched.
- [Native Grist integration](tools/README-native.md) exercises edits, discarded responses, concurrent edits, and portable restoration.
- [Native source controls](tools/README-source-controls.md) run five paired destination controls (`healthy`, `wrong-reference`, `frozen-formula`, `plus-three-formula`, and `display-text-reference`) against retained Notion traces.
- [CLI network denial](tools/README-offline.md) tests restoration and editing with no external route in the CLI process tree.
- [Adversarial benchmarks](benchmarks/README.md) retain fixed denominators, baseline outputs, and raw evidence.
- [Performance measurements](tools/README-perf.md) cover historical `perf_route.py` recipe comparisons and `perf_compare.py` alternating `before` and `after` build comparisons.

Design references and domain definitions live in [architecture](docs/architecture.md), [type sketch](docs/type-sketch.md), [rationale](docs/rationale.md), [GLOSSARY.md](GLOSSARY.md), and [architecture review evidence](docs/review-evidence.md). Their proposed interfaces are design sketches rather than the CLI reference.
