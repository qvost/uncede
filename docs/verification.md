# Historical release09 verification status

This document retains the historical `release09` verification record untouched. For the latest accepted `release10` evidence, reproducible commands, and machine record, see [release10 verification](verification-release10.md) and [verification-release10.json](verification-release10.json).

This record separates implementation from observed native results. At `release09`, the bounded native Customers/Tasks implementation had completed its `release09` acceptance checks. Broader compatibility, the research architecture and benchmark leadership remain unverified.

## Native destination evidence

The task runs stock self-hosted Grist 1.7.23 with a dedicated local owner and disposable workspaces. Trusted fixture formulas use the native Python engine. This server is not evidence of production sandbox security.

The release09 run `.uncede-work/native-proof/native-api-06` passed 112 assertions across 11 newly created documents. It checked duplicate-name references, reassignment and rename behavior, formula recalculation, signed 32-bit boundaries, native backup, clean import, recovery after discarded successful responses, and preservation of concurrent owner edits. Its source observations are synthetic. Destination effects are bounded to 10,000 rows and 1 MiB of serialized request data. Process-local reuse of a preceding verified state still requires fresh access and history checks. Resumed and ambiguous effects require full observations.

The creation controls exercised one successful recovery and five safe stops. Losing a successful create response recovered the original native document through its actual alias with exactly one create attempt. Missing alias responses, an owner edit, restored data with changed history, a changed marker, and a changed active alias stopped without a second create request or migration writes.

Creation recovery requires exclusive control until migration or recovery finishes. Aliases and external markers are mutable. A privileged owner could copy the marker onto a second pristine document and reassign the alias after loss of the original primary ID. Allowed observations would then be insufficient to distinguish the replacement. Private access does not prove exclusive control. The implementation, assessment and plan disclose this premise. These controls do not establish server idempotency or detection of that indistinguishable replacement.

The release09 run `.uncede-work/offline-proof-07-native` restored `account-01/backup-03` through a fresh CLI process with only loopback in its network namespace. An actual external TCP connection failed. A restricted bridge admitted only the fixed Grist destination and newly imported documents. After a native document reload, edits recalculated 7 to 14 and retained the correct customer after renaming. No source or LLM credential was present.

That offline run checks captured data and actual destination behavior. It does not carry the separate source-trace reports and does not claim a fresh paired source-equivalence verdict. The paired native check described below is separate evidence.

The Grist backend remains outside that namespace. This establishes CLI network denial while admitting destination access. It does not establish Grist server network isolation or protection against malicious local code.

The separate `.uncede-work/native-proof/server-restart-01` stopped and relaunched the entire task-owned Grist backend through its managed owner. A direct native request failed while it was stopped. Fresh reads after relaunch matched the restored document's complete data, schema, and history. The shared Portless proxy and named address stayed available. Portless assigned a different internal port. The first post-start check stopped on that address change, then fresh reads used the new authoritative endpoint without repeating the restart. This proves local backend persistence, separate from the network-denied CLI experiment and the frozen benchmark's unexecuted whole-server-restart case.

These runs retain their exact executable hashes. Changes after a run require new evidence. Historical results are not silently attributed to a later build.

## Source and checker evidence

Capture uses explicit scopes, finite request and traversal bounds, raw response retention, and recorded visibility and consistency limits. Synthetic fixtures retain synthetic provenance. Hashes establish integrity, not service authentication.

Checking owns its source decoder, numeric comparison, formula interpretation, native reads, and verdict constructor. Shared artifact types contain no vendor evaluator. Missing required evidence stays unresolved.

Native source trace admission checks requests, values, record identities, API versions, step order, and actual response payloads. It still trusts collector provenance.

On December 6, 2026, `.uncede-work/native-notion/account-01` created a disposable Customers/Tasks fixture under the explicitly authorized parent page. Setup preserved its empty default paragraph. Capture retained 15 native observations with no reported capture limits. Three source traces exercised target rename, task reassignment, and five formula edits. The collector verified restoration of the original source values before admitting the traces.

After migration and restoration of a disposable destination copy, the main CLI independently matched 22 findings and left one nonrequired sharing finding unresolved. Its verdict was `checked` for the declared scope. The separately compiled checker repeated the paired native check with the same result. These results are in `009-check.json` and `010-independent-check.json`. The actual source token was supplied privately, used only in the bounded runtime process, and removed from runtime when that process ended.

The release09 standalone checker build under `.uncede-work/independent-build-v4` physically contained only artifact and checker sources. Its retained build and dependency metadata show no capture, migration, or main CLI dependency. Its executable SHA-256 is `c5c529891236194f562263e2e8ec54838dc2d3e7c29b03122db14b165fb36bd5`.

The release09 CLI assessed the retained native capture in `account-01/run-03`, migrated into a fresh document, and exported `backup-03`. Its executable SHA-256 is `12a6a495207b884879076fd5e6dbf368d37f7288fa7e380e581f651015512667`. The backup manifest digest is `0cbb7fe0e45d8eb7026021b3f08a71ec32b4bcd4079fde6b8b1c41fbf83487eb`. This used retained evidence, not fresh source requests. Ordinary migration remained partial until source traces were explicitly admitted in a separate checking session.

The `account-01/source-controls-02` run restored six disposable native documents and passed 39 control assertions. Both the release09 CLI and the separately built checker returned 22 matched findings for the healthy candidate. Every required obligation matched, and the nonrequired sharing finding remained unresolved. Both caught a wrong target between equal-name customers. Both also caught a constant Numeric formula whose initial result and formula metadata still matched. That failure required actual edit execution against the admitted native source traces. Probe restoration was checked. All 14 recorded inputs to the physical checker build still matched their retained hashes before reuse.

Full workspace verification for this build passed 99 Rust tests, formatting, strict Clippy, and the locked release build. The logs are `.uncede-work/verification/{tests-09,format-09,clippy-09,release-build-09}.log`. A separate read-only source review found no blocking defect in the creation recovery path under its explicit owner premise. Earlier reviews cover bounded effects, conditional reference writes, relation-observation conflicts, and capture-limit admission. Source review does not replace native execution.

## Benchmarks

The fixed public development suite contains 39 cases and 92 assertions. Missing evidence remains in the denominator. There are no held-out cases or external competitor measurements.

The release09 native hybrid run `.uncede-work/benchmark-runs/native-hybrid-06` was independently rescored from retained evidence. Its summary SHA-256 is `24a5a80111c87119a235b837fd2ebdfec68c012a14f39ce27762398b386cf0d3`. Uncede passed 21 of 39 protocol cases and 59 of 92 assertions. The native mapping recipe passed 9 assertions and the CSV snapshot route passed 4. Neither baseline implements preservation reports, so the full-case score does not fairly rank their migration behavior. This run combines synthetic source observations with native Grist operations. All systems had zero natively qualified cases. It retains positive row and creation response-loss recovery, safe handling when both successful creation and alias responses are hidden, missing-evidence controls, and isolated restoration with the original project and journal hidden.

Failed run05 is retained. Its R02 and R03 outcomes failed because the observer compared its URL without a trailing slash to the correctly normalized durable scope. The observer now normalizes its independently selected origin before the exact comparison. Its offline fixture uses a literal canonical URL, and all 21 focused tests pass. Run06 executed fresh documents and journals. No run05 receipt, frozen assertion, denominator or scorer was changed.

G06 lacks the frozen unsupported-formula edit finding. G08 exposes only a generic relation inventory entry for the multi-target relation. D01 lacks a native-channel byte-equality finding and the required redaction evidence. Those reporting gaps remain unpassed. P02, P03, P04, M03 and M05 do not receive matched or changed behavior credit from this synthetic-source run without admitted native source traces. Other unavailable scenarios also remain in the denominator. The separate actual-source controls above do not relabel these benchmark cases.

The competent native mapping recipe and Uncede both passed five native formula edit controls. The frozen-value baseline failed those controls. That baseline uses a CSV round trip followed by typed API population. It is not Grist's ordinary CSV importer.

The release09 performance run `.uncede-work/performance/native-perf-v4-repeated-01` completed six excluded profiles and 30 measured trials. Each route ran five alternating repetitions at 100, 1,000, and 10,000 tasks, with one customer for every five tasks. All 36 trials passed their output checks, and no timed native HTTP request failed. The retained limiter review binds the actual profiles and executable hashes. `.uncede-work/verification/performance-v4-validation.json` checks all result and phase-receipt bindings, every native row audit, both executable hashes, and the harness hash.

Median elapsed seconds for Uncede were 0.845, 1.427, and 6.973 at those sizes. The competent native mapping recipe took 0.518, 1.025, and 5.147 seconds. Full ranges and all repetitions are retained in the summary and trial receipts. Both routes included capture import, shared assessment, and the same checker. Uncede also performed durable recovery and guarded writes. Complete native row audits and the separate checker ran outside the timed path. Native request work dominates the small excluded sample. At the largest size, assessment, checking/report output, and guarded native writes all contribute. The Python controller profiles do not identify individual Rust instruction costs. These measurements come from one local server with uncontrolled warm caches. They do not establish a performance advantage or a world ranking. Historical release08 timings remain historical. Later builds require new measurements.

## Remaining limits

- The first formula rule is integer doubling with signed 32-bit inputs. General formula compatibility is unverified.
- Source sharing, page bodies, rich text formatting, multi-target relations, and arbitrary workspace behavior are outside the first route.
- Capture is not an atomic workspace snapshot. Missing observations and detected drift remain unresolved or blocked.
- Recovery reconciles supported interrupted effects and conditionally recovers lost create responses under the stated owner premise. Missing or conflicting identity evidence, legacy journals without claims, and ambiguous backup imports stop without blind retries.
- Small native backups and clean restores have run. Behavior near the 512 MiB bound is unverified.
- The research campaign, minimized failures, and scoped loss-witness library remain incomplete. An omitted field alone cannot establish a loss witness.
- Rust 1.89 is the declared minimum. That release09 verification used Rust 1.99.1 and does not establish minimum-version compatibility.
