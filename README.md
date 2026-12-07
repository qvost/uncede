# Uncede

Uncede moves a selected Notion database scope into self-hosted Grist, keeps the original source evidence, and checks declared behavior independently. It is a local-first Rust CLI from Shaligram Labs.

The migration runtime uses fixed translation rules and has no LLM dependency. It handles capture, direct translation, a SQLite recovery journal, native Grist backup and restoration, and independent checking.

## What the bounded route supports

The first route supports plain text titles and rich text, numbers, checkboxes, relations with at most one observed target, and exact integer doubling with signed 32-bit inputs. Formula outputs use Grist's native `Numeric` column type. Unsupported properties, multi-target relations, and general formulas remain blocked or explicitly disclosed.

## Current status and historical evidence

For the historical `release09` build, the disposable native Notion route passed capture, migration, paired edit checks, standalone checker execution, backup, and restoration. That `release09` run passed the declared reference and formula checks while leaving source sharing unresolved. Fixes and performance work are currently in progress, so the `release09` results in [verification status](docs/verification.md) apply only to that historical build. They do not claim a new benchmark score, general Notion compatibility, or speedups for current builds.

## Build and try a synthetic fixture

The declared minimum Rust version in `Cargo.toml` is `1.89`, though `release09` builds used Rust `1.99.1` and `1.89` has not been independently exercised.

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

- [Verification status](docs/verification.md) records the historical `release09` evidence and remaining open limits.
- [Native Grist integration](tools/README-native.md) exercises edits, discarded responses, concurrent edits, and portable restoration.
- [Native source controls](tools/README-source-controls.md) test healthy, wrong-reference, and frozen-formula destinations against retained Notion traces.
- [CLI network denial](tools/README-offline.md) tests restoration and editing with no external route in the CLI process tree.
- [Adversarial benchmarks](benchmarks/README.md) retain fixed denominators, baseline outputs, and raw evidence.
- [Performance measurements](tools/README-perf.md) enforce equal work, excluded profiling, and repeated runs.

Design references and domain definitions live in [architecture](docs/architecture.md), [type sketch](docs/type-sketch.md), [rationale](docs/rationale.md), [GLOSSARY.md](GLOSSARY.md), and [architecture review evidence](docs/review-evidence.md). Their proposed interfaces are design sketches rather than the CLI reference.
