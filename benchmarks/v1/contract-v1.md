# Versioned development-native contract for `v1` (`RefList`)

This contract defines the finite `v1` development-native corpus, admission criteria, scoring rules, and performance protocol for Uncede's Notion-to-Grist route under `benchmarks/v1/`. It is a frozen design contract prepared ahead of `v1` candidate execution. No `v1` implementation, `v1` native campaign, `v1` baseline run, or `v1` performance comparison has executed under this document yet.

Claims under this contract cite pinned Notion `2026-12-01` API documentation ([Page property values](https://developers.notion.com/reference/page-property-values); [Retrieve a page property item](https://developers.notion.com/reference/retrieve-a-page-property)) and the pinned Grist `v1.7.23` data format specification ([Grist v1.7.23 Data Format](https://raw.githubusercontent.com/gristlabs/grist-core/v1.7.23/documentation/grist-data-format.md)).

---

## 1. Historical immutability and scope boundaries

1. **Immutable `v0` benchmark and verification files.** [benchmarks/suite.json](../suite.json), [benchmarks/score.py](../score.py), [benchmarks/provenance.json](../provenance.json), [benchmarks/CONTRACT.md](../CONTRACT.md), and all retained verification records (`docs/verification*.md` and `.json`) must remain byte-identical. All prior `v0` hybrid runs (`release10` and `release11`) remain `0` native-qualified.
2. **Public development partition, not held-out.** Visible fixtures authored under `benchmarks/v1/` are public development cases accessible to implementation agents. They are never clean held-out evaluation. Any future held-out partition (`suite-heldout-v1.json`) requires separate blinded authoring, committed manifest digests ahead of candidate tuning, and withheld literal source expectations.
3. **Authorized Notion scope and absent real-user pilot.** The current authorized Notion scope supplies one private disposable parent page for test database provisioning and specifies no read-only real-user pilot scopes (`NONE`). Before provisioning or trace writes, execution must verify integration access and parent page contents, create an isolated task-owned child container if the parent is populated, and bind exact created data-source and page identities from provisioning receipts. Broad capture access never grants source mutation authority. Independent real-user pilot diversity remains unverified and is a separate generalization metric, not a mandatory authenticity condition for authored `v1` development cases.
4. **Unchanged out-of-scope features.** Bounded wider numeric formulas, rich-page archival, and `source_sharing_equivalence` remain outside `v1`. `RefList` support never closes those gaps, and `source_sharing_equivalence` stays `Unresolved`.

---

## 2. Profile compatibility and `RefList` semantics

### 2.1 Profile-preserving `v0` compatibility and plan pins

1. **Omitted profile defaults to `v0`.** Contracts and plans omitting `behavior_profile` default to `v0` (`v0-single-ref-int32-double`) with byte-identical legacy serialization and SHA-256 digests. Frozen `G08` has complete single-page source observations (`has_more: false`, `next_cursor: None`, `next_url: None`) and evaluates to `Unresolved` under `v0` solely because `targets.len() > 1` is outside `v0`. Preserving the `v0` default keeps `G08` unchanged.
2. **Explicit `v1` opt-in and fail-closed checks.** New `v1` contracts and plans must record the expanded `RefList` profile explicitly and bind it through candidate, backup, clean restore, and standalone `exitcheck`. Unsupported, unknown, or conflicting profiles fail closed.
3. **Compiler and executable pin preserved.** Profile compatibility never bypasses the `Plan` compiler and executable digest pin. Replaying an older plan with a different executable remains refused; same-build plan reconstruction still validates all declared choices.

### 2.2 Bounded `RefList` semantics

1. **Duplicate-free target identity membership.** An array representation in Notion payloads or Grist `RefList` (`["L", ...]`) does not establish stable semantic ordering across captures, pagination, or edits. Under `v1`, `RefList` obligations require exact target-table `RefList:<TargetTable>` column metadata and duplicate-free set equality of mapped target row identities across `0`, `1`, `2`, and `>25` targets. Reference ordering preservation stays `Unresolved` until verified source ordering semantics and an explicit contract establish it.
2. **Typed encodings and rejected counterfeits.** Per Grist `v1.7.23`, `RefList:<TableId>` stores `["L", row_id_1, ...]` or `null` in standard `/records` JSON and `["r", "<TableId>", [row_id_1, ...]]` under `?cellFormat=typed` (write-only `["l", ...]` lookup forms never appear in reads). Checking must reject wrong target tables, scalar `Ref:` columns, `Text` columns (including comma-joined display-label lists), truncated target lists, duplicate targets, fractional numbers, booleans, invalid row IDs (`0` or unmapped IDs), censored cells (`["C"]`), and error cells (`["E", ...]`). Empty source relations still require verified target-table identity and `RefList:<TargetTable>` column metadata, accepting `null` or the empty list representation verified on the pinned Grist `1.7.23` server.
3. **Wider formulas excluded.** Any wider numeric formula fragment remains outside `v1`. Notion Formula 2.0 null-operand outcomes require native source observations per expression form and cannot rely on a universal null assumption.

---

## 3. Development-native corpus requirements (`suite-dev-v1`)

1. **Freeze before candidate execution.** Freeze the `v1` contract, case manifest, and literal expectations before calling any candidate migrator or baseline adapter. Candidates never supply expected answers, author observer receipts, or remove obligations.
2. **At least two structurally distinct authored schemas.** The `v1` corpus must include at least two genuinely different authored Notion schemas (different table topologies and relation roles, not merely altered row counts, IDs, or labels on Customers and Tasks). Self-referencing relations may be included if actual source support and bounded scope permit.
3. **Required coverage conditions.** Across the frozen corpus, cover:
   - `0`, `1`, `2`, and `>25` relation target membership, with `>25` targets triggering inline `has_more: true` truncation and complete `/v1/pages/{page}/properties/{property}` pagination.
   - Target removal, target reassignment, target `title` rename with stable target identities, and duplicate display names distinguished by source identity and auxiliary fields.
   - Complete observations contrasted with missing evidence: incomplete pagination, unestablished linked-source visibility (where empty-looking relations remain `Unresolved` rather than empty), `request_status.incomplete`, unobserved properties, and null/scalar/unsupported features returning truthful `Unresolved` outcomes.
   - Positive candidates paired with genuine broken controls: wrong target identity, truncated `RefList`, scalar `Ref:` downgrade, `Text`-list counterfeit, duplicate target IDs, and incomplete source enumeration.
   - Stale candidate control where a concurrent external edit marks run freshness `stale` without silent overwrite, plus verified source restoration and destination scratch restoration receipts that preserve failures rather than hiding them.

---

## 4. Independent checking, retention, and admission rules

1. **Independent checking seam (ADR 0001 and ADR 0002).** `uncede-check` and standalone `exitcheck` must share no semantic decoders, normalizers, or formula evaluators with `uncede-migrate`. They consume admitted contracts, original raw captures, native source traces, and independent Grist `1.7.23` reads (`?cellFormat=typed` and metadata endpoints).
2. **Purpose-specific `BoundedCas` structural closure.** Retain purpose-specific roots (`capture`, `contract`, `candidate`, `evaluation`, `source_trace`, `backup`, `stale_probe`) with complete transitive closure, pre-read distinct-object and byte limits, SHA-256 verification on read, and atomic complete publication. `uncede-artifact` validates structural integrity and closure only without interpreting semantics or broadening portable backup roots. Independent verification must traverse required roots and reachable typed edges rather than trusting a producer index or unrooted file scanning.
3. **Separate integrity, admission, diversity, and capabilities.**
   - SHA-256 digests establish byte identity only. Promoting a run to `native` requires an explicit out-of-band admission decision verifying live source and destination receipts, clean non-contaminated provenance, absence of `synthetic` or `replayed` tags, and physical `exitcheck` execution.
   - Separate per-case and per-obligation `native` admission from corpus diversity (`>=2` distinct schemas and `>25` links). Replaying an earlier capture against a new destination build remains `hybrid`, never fresh source-native evidence.
   - Separate capability findings (`owner_only`, `consistent_destination_state`, `captured_scope_complete`, `identity_coverage`, `native_channel_byte_equality`) from source-equivalence findings (`Matched` on snapshot vs `Matched` on native edit traces vs `Unresolved` on missing traces or sharing).

---

## 5. Scoring, denominators, and baseline channels (`score_v1`)

1. **Separate `native` and `hybrid` denominators.** Report `native_qualified` and `hybrid` counts separately per behavior family (`identity`, `scalar`, `single_ref`, `ref_list`, `formula_snapshot`, `formula_edits`, `ref_edits`, `recovery`, `offline`, `isolation`). Never merge families into one weighted score, never use synthetic runs to inflate `native_qualified`, and keep `unavailable`, `failed`, and missing cases in their declared denominators.
2. **Separate preservation, gaps, broken detection, and silent loss.** Report supported preservation recall (`Matched`), materialized snapshot vs edit split (snapshot `Matched` with edit `Unresolved`), truthful `Unresolved` gap/inventory recall, known-broken detection (`Changed`), false alarms on valid controls, silent loss (`Matched` where an admitted counterexample establishes `Changed`), and unsupported matches on missing evidence (must remain `0`).
3. **Behavior-only baseline inspection vs unavailable reports.** When a baseline (such as `manual-native` or an API-derived CSV baseline) emits no preservation report, mark `report_metrics: "unavailable"` and evaluate destination preservation independently by inspecting its actual Grist `1.7.23` tables, `Ref:` or `RefList:` metadata, typed cell values, and formula recalculations after edits. Never represent missing report generation as `0` preservation or measured silent loss.
4. **Accurate channel disclosure and equal information.** CSV generated from retained API captures must be labeled `api_derived_csv`, never as an actual Notion native export. Because no actual authorized Notion native export has been supplied, do not invent or simulate export-only runs. Disclose API read scopes, extra request counts, competent baseline tuning, and manual repair effort; keep export-only and API-augmented comparisons in separate tables if a true export is later supplied.

---

## 6. Performance contract (`v1`)

1. **Pinned builds, frozen workloads, and separated routes.** Compare immutable baseline and new release builds (`perf_compare.py` style) separately from recipe/baseline comparisons (`perf_route.py` style), using pinned Grist `1.7.23` and pinned `Notion-Version`. Separate remote rate-limited Notion capture measurements (`>25`-link property pagination, HTTP request counts, `429` and `529` retry delays) from local synthetic scaling (`100`, `1,000`, `10,000` tasks).
2. **Fresh documents, environment disclosure, and excluded profiling.** Every trial uses a fresh destination document and clean run directory. Before timing, record OS, CPU count, load average, memory, free disk space, `rustc` and Grist `1.7.23` build digests, Grist sandbox flavor, cache policy, resource limits, tuning parameters, and host `perf_event_paranoid`. Run `1` excluded profiling/warmup pair before timed pairs; keep CPU profiling or Criterion microbenchmarks outside timed measurements.
3. **Five interleaved pairs and full work accounting.** Execute at least `5` interleaved pairs per workload (`A/B/A/B/...`). Report separate stage medians and full ranges (`capture`, `assess`, `write`, `check`, `backup`, `restore`, `total`), peak RSS, HTTP request counts and HTTP error counts, and CAS, journal, and stdout bytes.
4. **Outside-timer correctness and guard integrity.** Run independent all-row native output audits and paired standalone `exitcheck` outside the timed window. Any incomplete, errored, or no-op run invalidates the measurement rather than winning. Optimization work must preserve `PatchReferences` `require` external-edit guards and per-page drift/completeness guards unless equivalent coverage, visibility, and consistency are proved. Make no speedup multiplier promises or global ranking claims from narrow benchmark runs.

---

## 7. Open decisions before freezing `suite-dev-v1.json`

1. Select the exact two structurally distinct authored schemas for `suite-dev-v1.json` and confirm whether a self-referencing relation belongs in one of those two schemas.
2. Verify the exact empty `RefList` encoding returned by the pinned local Grist `1.7.23` server under `?cellFormat=typed` (`null` vs `["r", tableId, []]`) before freezing typed-read assertions.
3. Confirm the exact `behavior_profile` field identifiers (`v0` omitted default vs `v1` `RefList` identifier) and `BoundedCas` caps for `>25`-target trace closures.
4. Confirm Grist sandbox flavor (`gvisor`, `pyodide`, or disclosed disabled fixture) and profiling strategy under `perf_event_paranoid = 2` ahead of the Stage 3 performance campaign.
5. Confirm whether baselines in `v1` stay limited to `manual-native` and `api_derived_csv` or whether an authorized native Notion export will be supplied separately.
