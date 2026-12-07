# Migration crate reference

`uncede-migrate` constructs a candidate Grist document from immutable Notion observations and a separately frozen behavior contract. It returns no checking verdict. Its source decoder does not import the Capture or Checking implementations.

## Public operations

| Operation | Result |
| --- | --- |
| `assess(AssessRequest)` | Stores the evidence, frozen contract, deterministic plan, blockers, and disclosures in a local run directory. |
| `load_plan(run_dir, digest)` | Reconstructs the plan from original evidence and rejects a different stored target program or compiler fingerprint. |
| `migrate_candidate(MigrateRequest)` | Creates or resumes the run's new isolated document and returns an unevaluated `CandidateResult`. |
| `backup(BackupRequest)` | Downloads a native `.grist` SQLite file, checks stable destination observations and SQLite integrity, and returns a `BackupManifest` digest. |
| `restore_backup(RestoreRequest)` | Imports that backup into a new isolated document and copies its evidence graph to a new local run directory. |

`GristConnection` holds an API token only in memory. Its debug output redacts the token. HTTPS is required except for a loopback destination. Redirects are disabled.

## Supported translation

The initial route supports plain title and rich text values, numbers, checkboxes, single references between captured tables, and the reviewed formula `prop("Number property") * 2`.

Formula operands must contain integers in the signed 32-bit domain at capture. The destination formula uses `Numeric`, including when the source input is an integer. The compiler emits its own formula template and generated column identifiers.

Mappings retain source data source, property, and record IDs. Distinct source rows retain distinct dense destination row IDs even when their displayed names match. Relations resolve by source identity. Required relations with uncaptured targets block migration.

Unsupported formula materialization requires an explicit request and records a `Materialized` disposition. The retained value carries no recalculation claim. Other unsupported fields receive an `Omitted` disposition and a reason. An unsupported field required by the frozen contract blocks writes.

## Write recovery

`run.lock` permits one writer. A local SQLite journal uses WAL and full synchronization. Before remote writes, the journal persists the plan digest, destination binding, owner, desired effects, and row allocations.

The write sequence creates tables, adds reference columns, inserts rows with explicit IDs, and then reconstructs references. Each effect records its destination state before the request. An interrupted request is reconciled against actual state before any retry.

Reference updates use native `BulkAddOrUpdateRecord` with the previously observed row fields as predicates, `add=false`, and `on_many=none`. A racing owner edit prevents the affected row from matching. Unexpected state changes stop the run and preserve the edit.

Document creation and backup import have no established idempotency key. The journal records intent before either request. If the response is lost before an authoritative document ID is stored, the run stops as ambiguous. A repeated command does not create another document.

## Destination isolation

Before document creation or backup upload, the client reads the current principal and the workspace access inventory. Before sensitive document writes, it reads the document access inventory.

The client calculates effective access from direct access, parent access, and `maxInheritedRole`. It rejects a restricted inventory, another effective principal, public access, anonymous access, an unknown role, or an unobserved owner. A caller-supplied boolean cannot establish isolation.

Access checks observe server permissions at request time. They do not prevent the owner from deliberately changing sharing during or after migration.

## Backup scope

The `.grist` file is a native portable document. Independent checking also needs the object store and `BackupManifest` digest because the frozen contract, mappings, and source observations remain separate artifacts. Restoration copies those artifacts to its new output directory and returns a candidate that still needs Checking.

Backup publication is atomic and refuses to overwrite an existing file. The SQLite file must pass `PRAGMA quick_check` and contain Grist metadata tables. Those checks establish file structure, not behavior preservation.

## Verification

The focused suite runs with `cargo test -p uncede-migrate --lib`. Strict linting runs with `cargo clippy -p uncede-migrate --all-targets -- -D warnings`.

The HTTP fault fixtures are synthetic protocol tests. They cover lost responses, duplicate prevention, an edit between observation and reference writes, stale state, ambiguous creation, isolation, evidence reconstruction, and explicit materialization. They do not establish native Grist or Notion compatibility. Native integration receipts are retained separately by the project integration workflow.
