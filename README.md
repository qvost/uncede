# Uncede

Uncede is a Rust CLI from Shaligram Labs. It runs locally, moves selected Notion databases into self-hosted Grist, retains the source evidence, and independently checks declared behavior.

The runtime uses fixed translation rules and does not call an LLM. It records migration writes in SQLite and can back up and restore native Grist documents.

## Current development

The current code adds an explicit `v1-reflist-int32-double` behavior profile, bounded native relation-property pagination, and recovery for ordered Grist action bundles. The default assessment profile remains `v0-single-ref-int32-double`. The historical release11 results below apply to the earlier snapshot.

The [10,000-task batching comparison](docs/benchmarks/migration-batching.md) completed five alternating pairs on a native Grist destination. Median import, assessment, migration, and checking time fell from `7,354.2 ms` to `7,125.6 ms`. Timed HTTP requests fell from `123` to `77`. The timing ranges overlap, one pair regressed, and the journal grew. This is a synthetic-source measurement with unresolved native source edit obligations.

On Linux, `migrate --background` starts a detached job and returns its state and result paths. Read progress with `jobs status --run <run directory>`. Returning from the launcher does not mean migration or checking has completed. See the [background job guide](crates/cli/README.md).

The current source passed `211` Rust tests with Rust `1.89.0`, `180` benchmark Python tests, `22` tool Python tests, strict all-target workspace Clippy, and formatting checks. Both Python suites completed without warnings.

## Download v0.1.0

The [v0.1.0 release](https://github.com/qvost/uncede/releases/tag/v0.1.0) provides a Linux x86_64 GNU archive containing `uncede` and the independently built `exitcheck`. Download `SHA256SUMS` with the archive and run `sha256sum --check --ignore-missing SHA256SUMS` before extracting it. The release also includes the source inventory, verification results, and check logs. See the [public release verification record](docs/verification-v0.1.0.md) for scope and platform limits.

The earlier local bundle remains at `.uncede-work/releases/uncede-local-12-linux-x86_64.tar.gz`. Its [release12 verification record](docs/verification-release12.md) and [machine-readable record](docs/verification-release12.json) describe that historical, uncommitted snapshot. They are preserved separately from the public release.

## Release11 behavior (historical)

The verified `release11` route supports plain text titles and rich text, numbers, checkboxes, relations with at most one observed target, and exact integer doubling with signed 32-bit inputs using `prop("...") * 2`. Formula outputs use Grist's native `Numeric` column type. General formulas, multi-target relations, and other unsupported properties remain blocked or explicitly disclosed in that release.

Missing, `null`, or out-of-domain doubling operands fail the integer-domain check. The formula is `Omitted` and blocks migration when required, unless `--materialize-unsupported-formulas` is passed. Materialization retains the captured result without a recalculation claim. The affected `EditTrace` obligations remain `Unresolved`.

## Historical verification

The [release11 verification record](docs/verification-release11.md) and [machine-readable record](docs/verification-release11.json) cover baseline commit `ba7b1703894feee075444059a3f7f5b484922a50` and its frozen `205`-file snapshot. They record `126` Rust tests, `3` restart-tool Python tests, strict workspace Clippy, and formatting checks before six Python-only review fixes. After those fixes, `120` benchmark Python tests, formatting, and diff checks passed. The Python log includes an existing SQLite `ResourceWarning`. These results apply to that snapshot, not subsequent source changes.

Uncede passed `39 of 39` cases and `92 of 92` assertions in the frozen public development benchmark. All three systems remained `hybrid`, with `0 of 39` native-qualified cases. Only Uncede received the retained native source subset. The baselines ran native destination migration steps without preservation reports, so their unavailable report metrics do not measure silent loss or missing native behavior. The results do not establish general Notion compatibility, held-out generalization, or a comparative ranking.

Standalone `exitcheck` returned `checked` with `22` required matched obligations on the retained Customers and Tasks fixture. The operational controls covered a managed backend restart, offline restoration, and cleanup with no retained application servers. The disposable Grist fixture had its Python sandbox disabled, so these runs do not establish production sandbox security. `release11` included no new performance comparison. Earlier timings remain in the [release10 record](docs/verification-release10.md).

The full records retain exact metrics, evidence digests, and limits. Raw captures, local receipts, runtime state, and binaries are not included in a clean clone. See the [documentation index](docs/README.md) for the historical records and reproduction guides.

## Build and try a synthetic fixture

The declared minimum Rust version in `Cargo.toml` is `1.89`. The workspace suite and the independent checker both passed with Rust `1.89.0`. The local CLI release build and strict Clippy check used Rust `1.99.1`.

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

`capture import` seals a reproducible fixture and retains its synthetic origin. `assess` reads it and writes a frozen behavior contract and migration plan into the run directory. Use the same compiled executable for `assess` and `migrate`, because plans bind to the exact compiler build.

`--reference-rename <TEXT>` sets the literal customer title for the rename probe. It accepts 1 to 256 characters, at most 1024 bytes, with no control characters. `--destination-row-order <source-id|reverse-source-id>` sets deterministic row allocation in the plan. The default is `source-id`. `load_plan` verifies these choices.

`--materialize-unsupported-formulas` retains unsupported formula results as frozen values. Numeric and `null` results use `Numeric` columns. Materialization makes no recalculation claim and leaves edit-trace obligations `Unresolved`.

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

Object keys follow struct field order. Parse the JSON instead of relying on key order or whitespace.

The binaries stream `stdout` through a 64 KiB buffer. An I/O, flush, or serialization error can leave partial output, write an error to `stderr`, and exit with code `1`. Check the exit code before parsing.

Compact output and `--pretty` affect `stdout` only. Objects under `objects/` and `.ref` files keep their serialization and SHA-256 digests.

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

Repeat `--source-trace` for each applicable source trace. Without admitted source traces, destination-only observations cannot establish source equivalence.

If the source relation corresponds completely but the destination stores `Text` instead of a native `Ref:`, checking reports `Changed`. With a matching `--probe-copy` rename grant, it runs a bounded rename, query, and restoration sequence. The finding remains `Changed`.

If another process changes the disposable copy after authorization, `evaluate` rejects the stale probe without probe writes and marks the finding `Unresolved`. Restoring the copy does not count as a new positive evaluation.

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

## Limits of the verified release11 route

- General Notion formulas, page bodies, rich text formatting, multi-target relations, source sharing, and arbitrary workspaces are outside this release's scope. The supported doubling formula requires signed 32-bit integer inputs. Missing, `null`, or out-of-domain inputs block required formulas unless explicitly materialized, and edit-trace obligations remain `Unresolved`.
- Capture uses bounded reads without an atomic workspace snapshot. Missing observations and detected drift stay unresolved or blocked.
- After a lost create response, recovery checks the document's alias, run marker, primary identity, scope, access, pristine schema and data, and native history. This requires exclusive destination control because aliases and markers are mutable. If the primary ID was never received, a copied marker and reassigned alias can make a pristine replacement indistinguishable from the original.
- Missing or conflicting identity evidence stops recovery without another create request. Ambiguous backup imports and older journals without a creation claim also stop.
- Portable backups are capped at 512 MiB, and behavior near that limit is unverified. A destination request may contain at most 10,000 rows and 1 MiB of serialized JSON. Migration splits larger row groups deterministically and checks each serialized request before sending it. An oversized row or schema stops migration before a destination request. Source pagination does not set destination request sizes.
- `validate_finding_inventory`, exercised by the `validate_inventory` example, checks 1-to-1 obligation identifier coverage only. Saved labels cannot create an `EvaluatedCandidate` verdict through deserialization.

## Crates and documentation

The workspace contains five crates:

- `artifact` defines shared evidence envelopes.
- `capture` retains bounded source observations.
- [migrate](crates/migrate/README.md) translates directly into Grist and recovers writes.
- [check](crates/check/README.md) interprets source evidence independently and owns preservation findings.
- `cli` connects the modules.

The checker has no capture or migration dependency and builds from only `crates/artifact` and `crates/check`. See [standalone checker build](tools/README-checker.md).

The [documentation index](docs/README.md) groups architecture proposals, operation guides, benchmarks, and historical verification. The [glossary](GLOSSARY.md) defines domain terms. Scripts in `tools/` and `benchmarks/` require the disposable resources named in their guides.

## License

Uncede is available under the [MIT license](LICENSE).
