# Disposable native Notion fixture

The capture crate can create a Customers/Tasks fixture below one explicitly authorized empty Notion page. It can then record native source responses to a frozen behavior contract and restore the edited fields. Credentials enter through `NotionConnection::new` at runtime. The connection cannot be serialized and its `Debug` output redacts the token.

Native account compatibility still requires a controlled account run. The focused loopback protocol tests use `EvidenceOrigin::Synthetic`. The public write APIs reject that provenance and reject a loopback connection.

## Provisioning API

```rust,ignore
let connection = NotionConnection::new(runtime_token)?;
let grant = ParentPageGrant::authorize(parent_page_url_or_uuid, true)?;
let fixture = provision_customers_tasks(
    ProvisionFixtureRequest {
        grant,
        output: private_setup_directory,
        bounds: CaptureBounds::default(),
    },
    &connection,
)?;
```

The boolean grants exclusive use of an empty disposable page. The collector accepts Notion page UUIDs and official HTTPS page URLs, including `app.notion.com/p/...`. It uses the UUID alone and always sends API requests to `https://api.notion.com`. It disables redirects and pins `Notion-Version: 2026-12-01`.

The collector checks the parent page and its complete child inventory before creating anything. On restart, it accepts only database children already recorded by that setup journal. It creates two databases with initial data sources. Customers has Name, Code and Active. Tasks has Name, Estimate, Customer and Double. C1 and C2 both have the title Acme, with Code north and south. T1 has Estimate `3`, references C2, and declares `prop("Estimate") * 2`.

The relation is one-way. Notion's relation cardinality `limit` is response-only, so the collector does not claim to impose a one-target schema restriction. The fixture contains one observed relation target.

`source-write.sqlite` records a durable intent before each create and records returned IDs before the next network operation. The associated ObjectStore retains redacted request and response receipts. A failed transport or ambiguous create response stops the operation. Restart does not blindly repeat a possibly completed POST. An explicit successful native rate-limit rejection can be retried within the configured bounds. Inspect a stopped intent and reconcile it manually before doing any further account work.

`fixture.ref` names the resulting `ProvisionedFixture`. `load_provisioned_fixture(path)` reads that immutable result. Its `scope` supplies the exact data-source IDs for `capture_notion`.

## Source trace API

Capture the created fixture, then freeze the behavior contract before granting edits. The fixture setup directory and trace output directory must be separate.

```rust,ignore
let session = DisposableSourceSession::authorize_fixture(
    &private_setup_directory,
    &capture,
    true,
)?;
let result = record_source_traces(
    RecordSourceTracesRequest {
        capture: &capture,
        contract: &frozen_contract,
        session: &session,
        output: private_trace_directory,
        bounds: CaptureBounds::default(),
    },
    &connection,
)?;
```

The boolean asserts exclusive write authority for the collector-created disposable fixture. It does not grant authority over an original workspace. The grant requires Native fixture and capture provenance, exactly the created data-source IDs, and exactly the three created page IDs. A capture with visibility gaps, drift, incomplete rows or an unsupported property family is rejected.

Before mutation, the collector reads both schemas and all fixture rows with explicit property projection. It compares the live values and edit markers against the frozen capture or its own previously verified restoration. It accepts only declared `BehaviorContract.steps`. Editable fields are literal unformatted text, number, checkbox and a relation with at most one captured target. Formula properties are read-only.

Each admitted step contains the actual PATCH or GET response. Property queries use the exact page and stable property ID. The collector does not compute formula answers, import migration semantics or import checker interpretation. Each trace names its exact capture and obligation, copies the frozen steps, and records one receipt per step. Attempt, preflight and restoration receipts remain separate.

After the sequence, the collector restores the original editable fields, queries both complete row inventories again, and reads the restored pages. It admits a trace only after restoration succeeds. Notion has no documented compare-and-swap write. These repeated reads detect some concurrent changes, but a race between a guard read and a write remains possible. An edit marker change or ambiguous PATCH stops automatic mutation and retains the active intent for manual reconciliation.

`RecordedSourceTraces.traces` lists the admitted evidence digests in the trace output ObjectStore. Every response body referenced by those traces must be present in the checker run ObjectStore before checking. Failed or incomplete traces do not return an admitted evidence digest. `failures`, `restoration_verified` and `complete` describe the bounded session outcome.

Native provenance is an assertion by the trusted collector, not cryptographic authentication of Notion. A caller able to fabricate artifacts remains outside that trust boundary.

## API references inspected

The implementation was checked against the official reference on December 6, 2026, after a Context7 lookup. These references establish documented request syntax. They do not establish account-level compatibility.

- [Create a database](https://developers.notion.com/reference/create-database) documents `initial_data_source` and the database's initial source inventory.
- [Create a data source](https://developers.notion.com/reference/create-a-data-source) distinguishes a database container from its data sources.
- [Create a page](https://developers.notion.com/reference/post-page) documents the `data_source_id` parent and property writes.
- [Update page properties](https://developers.notion.com/reference/patch-page) documents stable property IDs and editable property values.
- [Data source properties](https://developers.notion.com/reference/property-object) documents formula expressions, relation targets and the read-only relation limit.
- [Retrieve a page property](https://developers.notion.com/reference/retrieve-a-page-property) documents scalar replies and paginated property-item lists.
