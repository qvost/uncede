# Migration crate reference

`uncede-migrate` constructs a candidate Grist document from immutable Notion observations and a separately frozen behavior contract. It returns no checking verdict. Its source decoder does not import the Capture or Checking implementations.

## Public operations

| Operation | Result |
| --- | --- |
| `assess(AssessRequest)` | Stores the evidence, frozen contract, deterministic plan (`DestinationRowOrder::SourceId`), blockers, and disclosures in a local run directory. |
| `assess_frozen_with_allocation(AssessRequest, &BehaviorContract, DestinationRowOrder)` | Binds an explicit deterministic row order (`SourceId` or `ReverseSourceId`) into the reconstructible plan without modifying sealed source evidence. |
| `load_plan(run_dir, digest)` | Reconstructs the plan from original evidence using the stored allocation order and rejects a different stored target program, allocation order, or compiler fingerprint. |
| `migrate_candidate(MigrateRequest)` | Creates or resumes the run's new isolated document and returns an unevaluated `CandidateResult`. |
| `backup(BackupRequest)` | Downloads a native `.grist` SQLite file, checks stable destination observations and SQLite integrity, and returns a `BackupManifest` digest. |
| `restore_backup(RestoreRequest)` | Imports that backup into a new isolated document and copies its evidence graph to a new local run directory. |

`GristConnection` holds an API token only in memory. Its debug output redacts the token. HTTPS is required except for a loopback destination. Redirects are disabled.

## Supported translation

The initial route supports plain title and rich text values, numbers, checkboxes, single references between captured tables, and the reviewed formula `prop("Number property") * 2`.

The explicit `v1-reflist-int32-double` profile adds native reference lists with at most 100 distinct captured targets per field. Empty membership uses the native empty reference-list value. Nonempty lists require an acyclic table dependency graph so target rows exist before dependent rows are inserted. The default profile remains `v0-single-ref-int32-double`.

Every formula operand row must contain an integer in the signed 32-bit domain at capture. A `null` or out-of-domain operand fails that integer-domain check, marks the formula property `Omitted`, and blocks migration if required by the frozen contract unless `--materialize-unsupported-formulas` (`materialize_unsupported_formulas`) is set explicitly. With explicit materialization, `null` and numeric captured formula results map to `ColumnKind::Numeric` with `Disposition::Materialized` and no recalculation claim. The active doubling formula also uses `Numeric`, including when the source input is an integer. The compiler emits its own formula template and generated column identifiers.

Mappings retain source data source, property, and record IDs. `DestinationRowOrder::SourceId` assigns dense row IDs `1..=N` in source record order; `DestinationRowOrder::ReverseSourceId` reverses those dense destination row IDs (`N..=1`) while keeping distinct source rows bound to their own identities even when displayed names match. Relations resolve by source identity. Required relations with uncaptured targets block migration.

Unsupported formula materialization requires an explicit request and records a `Materialized` disposition. The retained value carries no recalculation claim. Other unsupported fields receive an `Omitted` disposition and a reason. An unsupported field required by the frozen contract blocks writes.

## Write recovery

`run.lock` permits one writer. A local SQLite journal uses WAL and full synchronization. Before remote writes, the journal persists the plan digest, destination binding, owner, desired effects, and row allocations.

The write sequence creates tables, adds reference columns, and inserts rows with explicit IDs. The legacy profile then reconstructs references through conditional updates. The v1 profile inserts complete reference-list values in dependency order.

Ordered effects share native action bundles capped at 1 MiB. The journal stores each batch's exact request digest and destination state before sending it. One native receipt binds the complete ordered bundle to one head transition. Aggregate verification checks the resulting state before one SQLite transaction completes all members. Conditional reference updates keep separate observation boundaries.

On restart, an unchanged head permits retry of the exact recorded request. A complete matching transition is reconciled without repeating writes. Partial results, conflicting receipts, or unrelated edits stop recovery. Older effect journals are recovered as singleton batches.

Reference updates use native `BulkAddOrUpdateRecord` with the previously observed row fields as predicates, `add=false`, and `on_many=none`. A racing owner edit prevents the affected row from matching. Unexpected state changes stop the run and preserve the edit.

Document creation and backup import have no server idempotency key. The journal records intent before either request, and neither a pending create nor a pending backup import is repeated. On resume after a lost create response, recovery can adopt the original document only with positive, rechecked observations matching its bound alias, external marker, workspace and organization scope, owner access, and pristine initial state under the exclusive destination control premise. Otherwise, recovery stops unresolved without sending a duplicate create request. An interrupted backup import without a durable authoritative document ID remains ambiguous and stops.

## Destination isolation

Before document creation or backup upload, the client reads the current principal and the workspace access inventory. Before sensitive document writes, it reads the document access inventory.

The client calculates effective access from direct access, parent access, and `maxInheritedRole`. It rejects a restricted inventory, another effective principal, public access, anonymous access, an unknown role, or an unobserved owner. A caller-supplied boolean cannot establish isolation.

Access checks observe server permissions at request time. They do not prevent the owner from deliberately changing sharing during or after migration.

## Backup scope

The `.grist` file is a native portable document. Independent checking also needs the object store and `BackupManifest` digest because the frozen contract, mappings, and source observations remain separate artifacts. Restoration copies those artifacts to its new output directory and returns a candidate that still needs Checking.

Backup publication is atomic and refuses to overwrite an existing file. The SQLite file must pass `PRAGMA quick_check` and contain Grist metadata tables. Those checks establish file structure, not behavior preservation.

## Verification

The focused suite runs with `cargo test -p uncede-migrate --lib`. Strict linting runs with `cargo clippy -p uncede-migrate --all-targets -- -D warnings`.

The HTTP fault fixtures are synthetic protocol tests. They cover lost responses, duplicate prevention, ordered batches, durable intent before HTTP, aggregate transition validation, legacy singleton recovery, an edit between observation and reference writes, stale state, ambiguous creation, isolation, evidence reconstruction, destination row allocation order, null operand blocking and materialization, and explicit formula materialization. They do not establish native Grist or Notion compatibility. The [10,000-task batching campaign](../../docs/benchmarks/migration-batching.md) measures the legacy profile against a native Grist destination with synthetic source data.
