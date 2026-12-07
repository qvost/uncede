# Uncede

Uncede moves a selected Notion database scope into self-hosted Grist, retains the original evidence, and independently checks declared behavior. It is a local-first project from Shaligram Labs.

The Rust CLI implements capture, direct translation, a SQLite recovery journal, native Grist backup and restoration, and independent checking. The migration runtime uses fixed rules and has no LLM dependency.

The first route supports plain text titles and rich text, numbers, checkboxes, relations with at most one observed target, and exact integer doubling with signed 32-bit inputs. Formula outputs use Grist's native `Numeric` type. Unsupported behavior remains blocked or explicitly disclosed.

The disposable native Notion route has run through capture, migration, paired edit checks, independent checker execution, backup, and restoration. The declared reference and formula checks passed. Source sharing remains explicitly unresolved. General Notion compatibility and benchmark leadership are unverified. See [verification status](docs/verification.md).

## Build and try a fixture

```sh
cargo build --release --locked --workspace

target/release/uncede capture import \
    crates/capture/tests/fixtures/customers-tasks/capture.json \
    --out captures/demo

target/release/uncede inspect --capture captures/demo

target/release/uncede assess \
    --capture captures/demo --out runs/demo
```

The declared minimum Rust version is 1.89. Current builds use Rust 1.99.1. The minimum version has not been independently exercised.

Assessment reads the sealed capture and writes a frozen contract and direct plan into the run directory. Use the same executable for assessment and migration because plans bind to the exact compiler build. Synthetic fixtures retain synthetic provenance.

Supply `GRIST_API_KEY` through the process environment. Select a dedicated workspace restricted to that credential's owner. Replace the example URL and workspace ID with the intended destination.

Keep the new destination under exclusive control until migration or recovery finishes. No person or process may copy its run marker to another document or reassign its recovery alias. Uncede checks effective owner access, but those access checks cannot prove this assumption.

```sh
target/release/uncede migrate \
    --run runs/demo --grist-url http://127.0.0.1:8484 --workspace 1

target/release/uncede check --run runs/demo
```

`migrate` creates a new document and invokes the independent checker. Exit code `2` means the report is partial. Missing native source traces leave edit obligations unresolved even when captured values match. A blocked assessment exits with code `3`. Operational errors exit with code `1`.

## Create a disposable Notion fixture

Create an empty Notion test page and connect a test integration with read, insert, and update content permissions. Supply `NOTION_TOKEN` through the process environment. Keep tokens out of command arguments and saved files.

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

Setup creates two customers named Acme with distinct identities, one task linked to the second customer, and a native doubling formula. Its JSON output reports the authoritative database, data source, and record IDs returned by Notion. Source probes record the frozen steps and check restoration. They supply no evaluator or expected answers. See [native Notion fixture operations](tools/README-notion.md).

For an existing selected scope, use `capture notion --scope scope.json --out captures/team`. The scope contains `instance` and a `data_sources` array of explicit IDs. Ordinary capture performs bounded reads only.

Destination probes require a separate existing, private disposable copy with matching contents. Ordinary `check` remains read-only.

```sh
target/release/uncede check --run runs/native \
    --source-trace '<retained trace digest or reference>' \
    --probe-copy '<disposable Grist document ID>'
```

Repeat `--source-trace` for each applicable source trace. Destination-only observations remain distinct from verified source equivalence.

## Back up and restore

```sh
target/release/uncede backup --run runs/demo --out backups/demo

target/release/uncede restore \
    --backup backups/demo --out runs/restored \
    --grist-url http://127.0.0.1:8484 --workspace 1

target/release/uncede check --run runs/restored
```

The portable directory contains `document.grist` and the evidence bound by its manifest. It excludes the recovery journal, unreferenced objects, and separate checker reports. Keep reports separately when retaining an audit record.

Restoration imports a new private document with a fresh journal. It needs the backup and destination access. It requires neither Notion nor an LLM. Successful import is not a preservation verdict. Later owner edits may legitimately differ from the historical capture.

A lost response when creating a migration document can be reconciled through its durable alias and bound run marker. Uncede checks the actual primary identity, scope, private access, pristine schema and data, and native history before adoption. This depends on the exclusive-control assumption above. Aliases and markers are mutable metadata, not server idempotency keys. If the primary ID was never received, a copied marker and reassigned alias can make a pristine replacement indistinguishable from the original document.

Missing or conflicting identity evidence stops recovery without another create request. Ambiguous backup imports and older journals without a creation claim also stop. The backup size limit is 512 MiB. Large-file behavior near that bound is unverified.

Destination action bundles contain at most 10,000 rows and 1 MiB of serialized JSON. Migration splits larger bundles deterministically and checks the actual request again before transmission. Oversized individual rows or schemas stop before destination requests. Source pagination does not set destination batch sizes.

## Implementation and verification

`artifact` defines shared evidence envelopes. `capture` retains source observations. `migrate` translates directly into Grist and recovers writes. `check` interprets source evidence independently and owns preservation findings. `cli` connects these modules.

The checker has no capture or migration dependency. It can be built from only the artifact and checker sources. See [standalone checker build](tools/README-checker.md).

Focused tools operate against explicitly designated disposable resources:

- [Native Grist integration](tools/README-native.md) checks edits, discarded responses, concurrent edits, and portable restoration.
- [Native source controls](tools/README-source-controls.md) check healthy, wrong-reference, and frozen-formula destinations against retained actual Notion traces.
- [CLI network denial](tools/README-offline.md) checks restoration and editing with no external route in the CLI process tree.
- [Adversarial benchmarks](benchmarks/README.md) retain fixed denominators, baseline outputs, and raw evidence.
- [Performance measurements](tools/README-perf.md) require equal work, excluded profiling, and repeated runs.

The [architecture](docs/architecture.md), [type sketch](docs/type-sketch.md), and [rationale](docs/rationale.md) remain design references. Their proposed interfaces are not the CLI reference. [GLOSSARY.md](GLOSSARY.md) defines the domain terms. [Architecture review evidence](docs/review-evidence.md) records the earlier document-only task.
