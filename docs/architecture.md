# Exit compiler architecture proposal

This is the original architecture proposal prepared on 2026-12-05 for Shaligram Labs. Its interfaces and file layout describe planned work, not the current API. See the [README](../README.md) for CLI usage and the [documentation index](README.md) for later verification records.

At the proposal review, two designs and the product documentation had been inspected. No source account had been connected, no migration had run, and no preservation result had been established.

## System purpose

The exit compiler reconstructs a selected workspace in an open destination and checks a declared set of behaviors. Its output is an ordinary editable destination document plus an evidence bundle explaining what still works, what changed, and what remains unresolved.

The research asks which behaviors can be reconstructed from the user's available observations and which additional authorized reads would resolve ambiguity. Migration need not wait for native information-loss proofs. The report must still identify missing information.

The proposed first route is Notion databases to self-hosted Grist. Grist supplies editing, references, formulas, and a portable document format. Those documented capabilities make a separate workspace editor unnecessary for this route.

## Initial scope

Start with a Customers/Tasks workflow. The user selects the source data-source identities. Capture records the exact selected scope instead of treating search results as the whole workspace.

| Behavior | Initial treatment |
| --- | --- |
| Stable record and property identities | Retain source IDs and captured names, including distinct records with duplicate names |
| Titles, plain text, booleans, finite numbers | Preserve typed values, with missing and null distinguished |
| One-way single-target relations | Reconstruct as native Grist references; multi-reference behavior is the next extension |
| One same-row formula family | Begin with `Estimate * 2`, where Estimate is an integer in `[-2147483648, 2147483647]` |
| Initial queries and selected edit traces | Compare actual native observations; disclose each check's evidence scope |
| Page bodies and other supplied export content | Archive when supplied, with integrity and scope findings; no editing-equivalence claim |
| Team sharing and inherited permissions | Unresolved in v0; restrict destination access to its owner |
| History, automations, layouts, unsupported formulas | Keep in the scope inventory as unsupported, unobserved, materialized, or archived |

The formula family initially excludes missing operands, coercion, division, dynamic time, locale parsing, and unsupported property references. Native fixtures must confirm even this small fragment. Out-of-domain operands or trace edits cannot inherit this fragment's recalculation evidence; they remain unresolved for that claim. An unsupported formula can retain a captured value only through an explicit materialized disposition. That value cannot satisfy a recalculation obligation. Schema/property-rename edit traces are a later extension.

The destination must work after source access and inference are disabled. References must be local. Future attachments require actual retained bytes rather than expiring source links. Ordinary destination editing, restart, and backup must not depend on a Shaligram-hosted account.

## Product documentation

The Notion documentation inspected for this proposal exposes stable property IDs, formula expressions in data-source schemas, computed values on pages, and relation IDs. It also states that page responses can truncate relations and that access to related data affects completeness. These constraints require identity-based translation and explicit pagination and visibility evidence. [Data-source properties](https://developers.notion.com/reference/property-object), [page property values](https://developers.notion.com/reference/page-property-values).

Grist's reference columns store record identities separately from display labels. Its documented interfaces support reference and formula columns, reading typed values, document copies, and document action history. The open repository describes its self-hosted edition and portable document format. These capabilities support the proposed writer and independent observer, but their integration still needs execution. [Reference columns](https://support.getgrist.com/col-refs/), [REST reference](https://support.getgrist.com/api/), [copying documents](https://support.getgrist.com/copying-docs/), [Grist source](https://github.com/gristlabs/grist-core).

The design does not assume that an integration can enumerate complete source permissions, that source reads form an atomic snapshot, or that an interface version pins all vendor behavior. Those claims need evidence of their own. [Notion's shared-responsibility documentation](https://www.notion.com/help/shared-responsibilities-model) also limits what a workspace export can restore.

## User workflow

The user selects the source scope and required behaviors, then inspects the assessment's gaps and any materialization or archival choices before requesting migration. The [README](../README.md) contains the implemented CLI commands.

Capture uses permitted reads and records their authority and limits. Export-only mode accepts an existing export and remains offline. Augmented mode obtains additional observations only through the explicitly supplied connection and read scope. Switching mode creates a new capture rather than rewriting the old one.

Assessment produces a plan, an immutable behavior contract, and expected limits. Structural and capability checks determine whether staging can begin. Behavioral verification follows migration. If a required behavior cannot be attempted, assessment reports the blocker before destination writes.

Migration creates one new isolated destination, imports into it, and invokes the checker. A checked outcome requires a matched finding for every required obligation, with admitted applicable evidence meeting its declared requirement, plus the destination-access requirement for the evaluated state. A required changed or unresolved finding produces a partial outcome. A partial outcome can still expose a useful private candidate, but lists every required gap. A user's acceptance of a degradation authorizes the chosen reconstruction; it does not turn that degradation into a preservation match.

Independent checking can later inspect the evidence and candidate without running the compiler. The report is derived from findings. It cannot invent a success classification or improve evidence strength.

## Module ownership

Use a local Rust program for capture and migration, with a separately buildable checker. Rust's private declarations and crate dependencies make accidental sharing of compiler internals harder. This is a proposed implementation choice, not a requirement for the research result. Research orchestration can use Python and subprocesses against versioned artifacts.

Capture, Migration, and Checking each own a set of domain decisions.

| Module | Interface | Hidden implementation and invariant owner |
| --- | --- | --- |
| Capture | `capture(request)`, `extend(request)` | Source traversal, observations, pagination, visibility gaps, times, consistency assessments, immutable capture roots |
| Migration | `assess(request)`, `migrate(request)` | Direct source interpretation, identity allocation, target program, restricted formula lowering, disposition choices, staged writes, run journal and reconciliation |
| Checking | `freeze(request)`, `evaluate(request)` | Admitted obligations, comparison rules, independent source expectations, actual destination probes, evidence requirements, findings and coverage |

Assessment calls `freeze` to fix the obligation inventory before compilation. The checker independently derives the observed feature inventory from source evidence and reconciles it with the requested contract. Unknown or unsupported observed features remain visible. Unobserved content outside the selected scope remains an explicit scope limit.

A small artifact crate supplies shared data definitions, schema decoding, and content digests. Capture, migration, and the standalone checker exchange these artifacts. Formula evaluation, vendor decoding, record matching, and finding policy stay outside the artifact crate. Transport structures stay private to their adapters.

The proposal gives Capture two input adapters, an existing export and permitted native reads. Grist remains part of the first migration route. A second implemented route must establish which behavior a shared connector interface could support.

These boundaries keep pagination and visibility policy in Capture, reconstruction and recovery policy in Migration, and claim rules in Checking. A forwarding module such as `transform-step` would own no policy and does not need a public interface.

## Proposed file ownership

At the review date, the directory contained design documents only. The layout below is the proposed layout from that date. The implemented workspace differs.

```text
crates/
  artifact/
    src/lib.rs              Versioned envelopes and public artifact types
  capture/
    src/lib.rs              Capture interface and invariant ownership
    src/notion.rs           Permitted reads, traversal, pagination
    src/export.rs           Archive ingestion and channel declaration
  migrate/
    src/lib.rs              assess and migrate, the public interface
    src/notion_grist.rs     Private source interpretation and Grist program
    src/formula.rs          Private restricted parser and reviewed lowering
    src/grist.rs            Concrete destination writes and reconciliation
    src/run.rs              Single-writer journal and dependency checks
  check/
    src/lib.rs              Frozen contracts and evaluate interface
    src/notion.rs           Independent source-evidence interpretation
    src/grist.rs            Independent native reads and scratch edit probes
    src/contract.rs         Obligation inventory and comparisons
    src/witness.rs          Scoped loss-witness checking
  cli/
    src/main.rs             exitc command handling and finding presentation
  exitcheck/
    src/main.rs             Independent checking executable
research/
  campaigns/                Untrusted hypotheses, separate worker outputs
cases/
  admitted/                 Reviewed cases and native evidence
  evaluation/               Held-out evaluation manifests and cases
```

The checker can depend on `artifact` and ordinary transport/storage libraries. It cannot depend on `migrate` or the capture module's semantic decoding. Sharing an HTTP client is different from sharing an interpretation of an empty relation. Keep the latter independent.

In the proposed call sequence, the CLI calls migration, migration performs route-specific work and invokes checking, and checking returns findings. Callers do not coordinate private parsing or journal helpers. The separate checking executable depends on checking and artifact definitions only.

## Data and evidence

The [type sketch](type-sketch.md) gives the proposed declarations. Four distinctions determine the data model.

First, known values, observed absence, unobserved values, and conflicting observations are different states. Null can be an observed value. An empty relation can have unknown completeness. A 404 can remain ambiguous between deletion and inaccessible state. Source adapters must not resolve that ambiguity without evidence.

Second, record identity includes the source instance and source object ID. Property identity is also retained. Names are labels. Allocate destination row identities before patching references. The identity map is a compiler claim that checking validates for uniqueness, coverage, values, and reference targets. A copied provenance label by itself is insufficient evidence.

Third, reconstruction and preservation answer different questions. A field can be native, materialized, archived, or omitted. A snapshot obligation may match a materialized value while the corresponding edit obligation remains unresolved or fails. The report keeps both results.

Fourth, evidence strength belongs to each finding. Captured-read comparisons establish observed agreement. Native traces establish agreement on the executed sequences. A bounded model certificate establishes a proposition about that model. None automatically establishes unrestricted equivalence on a changing vendor product.

Every plan records the capture root, frozen contract, translation-rule digest, compiler build, destination profile, and decisions. Every evaluation also binds the candidate document and checked destination state, checker build, and relevant environment. Grist history hashes can show state changes. Sharing and environment changes need separate evidence.

## Capture consistency

Capture owns the declared root identities, observation interval, source principal, interface version, pagination receipts, related-source access observations, and detected conflicts. Exhausting pages establishes only exhaustion of that enumeration under that principal and interval.

A workspace can change between requests. Re-read relevant schemas and modification markers and record detected drift. The capture may explicitly assume that the source remains unchanged. An atomic snapshot claim requires a native snapshot mechanism or equivalent evidence. Repeated reads alone do not prove it. Conflicts block obligations that require a consistent state.

Additional reads produce an immutable child capture. Reuse unchanged observation blobs, retain the parent root, and assign a new capture identity. Dependent plans and findings become stale unless re-evaluated against the new root. A source version string cannot substitute for this dependency binding.

Observation artifacts retain relevant application payloads and provenance, excluding authentication headers and credentials. If a payload needs secret redaction, record that transformation. A transformed payload cannot establish byte equality of the original native channel for an impossibility claim. Local workspace data remains local. Research campaigns initially use synthetic or explicitly contributed cases.

## Independent checking

The compiler supplies a candidate, never its own expected answers. Checking accepts the frozen contract, original evidence, and actual destination identity. It independently interprets source observations and queries Grist. It validates the candidate's proposed identity correspondence before using it.

Contracts describe a closed set of queries and edits. Start with field reads, reference-target reads, explicit field updates, and a query after each update. Each comparison states ordering, null/error handling, admissible inputs, and exact or justified numeric comparison. The candidate cannot change these rules or remove an obligation.

The initial formula fragment multiplies signed 32-bit integer inputs by exactly 2. Its outputs remain exactly representable as binary64 numbers. That restriction avoids a premature tolerance policy. It does not prove that Notion and Grist implement every edge case identically. Native controls and later counterexamples challenge the fragment, and unsupported expressions remain visible.

Source-native edits run only in explicitly authorized disposable workspaces. Production source capture stays read-only. For a customer's capture, source snapshot checks and destination-only edits can run without altering the original. Native fixture results remain evidence about the tested rule cases. They do not automatically satisfy an obligation requiring native execution of the customer's own edit sequence. If the required evidence is unavailable, that obligation remains unresolved.

The evaluate interface accepts an optional disposable probe session with separate source and destination write grants and verified fixture identities. Ordinary migration and rechecking omit it and consume only available recorded native traces. A saved case reference provides evidence, never authority to perform edits. Missing evidence produces an unresolved finding rather than a fabricated match or a rejected evaluation.

Checking has its own source and destination interpretation. It shares no normalized formula evaluator with the compiler. Independently authored examples, manual raw-response checks, and deliberate broken candidates challenge the checker. Content hashes establish artifact identity, not the truth of an observation. Contracts, collectors, native interpreters, and the review process remain part of the trusted implementation.

## Example workflow

This is a proposed acceptance case, not an observed vendor result.

1. A controlled source has customers `C1` and `C2`, both named `Acme`. Task `T1` links to `C2`. Its `Estimate` is `3`, and `Double` uses `prop("Estimate") * 2`. The contract freezes identity, reference, current-value, selected-edit, archive, and sharing obligations.
2. Capture retains schemas, all selected rows, complete required relation reads, and relevant computed values. A missing linked-source read remains a gap. It does not become an empty relation.
3. Migration creates both customers in a new isolated Grist document. It maps `T1` to the second customer's actual row identity, then emits a reviewed live formula. An unsupported feature remains named in the plan.
4. Checking compares captured values and reference targets through independent reads. On disposable native fixtures it renames `C2`, follows `T1`'s relation, changes `Estimate` to `7`, and observes `Double = 14` in both products. Merely observing `6` initially would miss a materialized-formula defect.
5. The report lists the native trace and snapshot findings separately. It also lists archived content and unresolved team sharing. When the required declared obligations pass, the user can continue in the owner-restricted destination and keep its portable backup.

Add a second trace that reassigns the task to `C1`. Add controls that merge duplicate names, truncate a relation, freeze a formula result, or mishandle missing data. The checker must distinguish these failures. These are future verification cases, not tests run for this architecture document.

## Destination writes and recovery

The migration module owns one mutable journal per run. Separate research workers write separate run directories and publish immutable proposals for later admission. There is no shared worker-written status file.

Use a local SQLite journal and content-addressed files. SQLite provides local crash-consistent transactions; it does not provide a transaction across a network request. Persist an allocation intent and stable desired identity before sending writes. When Grist assigns an ID, record that observed ID after the response or reconciliation, then use the completed mapping before patching references. Publish the proposed correspondence in the immutable candidate manifest so checking does not need the journal schema. Keep raw observation blobs immutable, and derive report summaries from findings rather than maintaining a second mutable counter set.

The v0 destination must be a dedicated single-owner environment or an equivalently verified isolated document. A new document in a shared parent can inherit access. Before importing sensitive data, inspect effective access assumptions including parent sharing and anonymous access. If the deployment cannot establish the required restriction, block staging. Destination administrators remain an explicit trust assumption. Source sharing equivalence remains unresolved.

| Event | Required response |
| --- | --- |
| Repeated migration command | Resume the same journal and candidate; do not implicitly create another |
| Timeout after a row write | Read actual state and reconcile by recorded identity and desired values before retrying |
| Timeout after document creation | Reconcile using supported run identity evidence; if the result cannot be identified, stop rather than create another blindly |
| Concurrent edits to the candidate | Mark the run stale; preserve edits and require a new run or explicitly scoped recheck |
| Changed capture, contract, rules, or destination profile | Refuse mismatched dependencies; create a new plan or evaluation |
| Checker interruption or error | Return interrupted or unresolved; never infer preservation from import completion |
| Abandoned candidate | Retain its exact identity for owner review; cleanup can target only known run-owned artifacts |

The proposal does not claim distributed rollback or exactly-once remote delivery. Batching and idempotent desired-state updates can reduce repeated effects, but ambiguous outcomes still need reconciliation. The proposed first implementation writes only to new documents and does not merge into an existing workspace.

An evaluation applies to a recorded state and interval. Subsequent edits can invalidate its findings. A later check reports a new evaluation; it does not rewrite the earlier historical result. Ordinary user editing remains available without a continuously running verifier.

## Information-loss research

For a deterministic allowed observation procedure E, a witness supplies feasible states x and y and a declared query q such that E(x) = E(y) while q(x) differs from q(y). A decoder receiving only E's output cannot guarantee the correct q for both states.

The query used to establish ground truth may be available to a privileged controlled experiment while excluded from the decoder's channel. State that distinction explicitly. If the decoder is also allowed to perform that query, the witness no longer establishes the same information limit.

Store hypotheses, model witnesses, and native witnesses separately. A hypothesis proposes a gap. A model witness establishes the condition for an explicit bounded source model. A native witness also needs evidence connecting feasible native states and the complete declared native observation procedure to that condition. Checking a model witness does not certify loss in a live vendor export.

Do not drop object IDs, archive metadata, timestamps, filenames, or inconvenient fields merely to obtain equal observations. A parser output equality proves a claim about that parser's delivered channel at most. Randomized observations require the appropriate claim about possible transcripts or distributions. Native nondeterminism may make a proposed witness unproved. The correct result then remains a hypothesis or unresolved gap.

A distinguishing read is useful when it actually separates the ambiguous states and falls within the supplied read authority. The inspector can search a finite set of permitted reads and minimize their measured cost. It may claim a minimum only relative to that enumerated set and cost model. Global minimum information acquisition is outside the initial claim.

The witness checker is a separate research operation that consumes versioned artifacts. Migration can proceed without a loss proof. Missing observations alone cannot prove that reconstruction is impossible.

## Research campaign

The proposed inference campaign runs separately from user migration. Each investigation begins with a named behavior and one failure hypothesis. Workers read product material, propose source workspaces or translation changes, run bounded experiments, challenge the result, and reduce the case. The retained result is an admitted rule, an independently supported failure, a reusable case, or a checked witness with an explicit scope.

Workers can propose code changes for review. They cannot edit frozen evaluation contracts, replace expected answers, or issue findings. Reviewed formula templates and translation rules enter a pinned deterministic release. Proposals do not become executable code on production user data.

The initial proposed budget is 10 million tokens. Five rounds of 20,000 tokens per investigation allow approximately 100 investigations. This calculation does not predict how many useful results the campaign will produce. Start with identity and relation failures, restricted formula edits, observability gaps, and checker failures. Product rate limits and human review may constrain throughput before inference does.

Measure admitted artifacts with distinct causes per million tokens, behavior coverage, human review hours, execution cost, and access cost. A hundred variants of one missing/null bug count as one cause with additional regression coverage. Stop increasing the budget if the campaign mostly produces duplicates or every workspace needs a separate interpretation.

Increase the budget to 100 million tokens only after the first campaign shows useful gains over competent baselines. Consider 1 billion only after later versions or additional routes reuse the results without repeated manual adapter work. Parallel workers still need independently established expected results.

## Evaluation and claims

The initial evaluation should measure independently reproduced preservation and accurate gap reporting for the declared Notion-to-Grist workflow family. It cannot establish complete workspace portability.

Freeze behavior families and hold-out manifests before candidate generation. Split by independently authored workspace structures, edit families, and product observation dates. Random rows from one generator template do not supply independent hold-out coverage. Protect held-out expectations from campaign access and record any contamination.

Compare native export plus Grist's ordinary importer where applicable, a reviewed manual mapping, property-based and differential generation, and a coding-agent baseline. Evaluate export-only and augmented modes separately with matched information access. Report token, execution, and human effort alongside results.

Report preserved queries and edit traces by behavior family, mismatches, silent loss, unresolved coverage, unsupported coverage, unintended access changes, and operator repair effort. Keep unsupported and unresolved obligations in the fixed inventory. Report a failed relation separately from title-preservation counts.

For a silent-loss measure, evaluate compiler/report claims against independently established expected results. Include correct controls and deliberately broken candidates. Report the tested denominator, not a universal zero-loss guarantee. Loss-witness results get a separate table with model/native scope and trust assumptions.

Publish the compiler, independently buildable checker, admitted synthetic cases, versioned evidence formats, and a reproduction protocol. Private user captures are not an open benchmark. External reproduction is a milestone, not an action performed in this task.

## Build sequence

Early milestones use disposable fixtures. No migration command is released for production use until recovery and destination isolation are integrated.

1. Define the artifact format and one independently authored Customers/Tasks contract. Capture a controlled native fixture and retain its visibility and consistency limitations.
2. Reconstruct values and identity-based references in an isolated Grist document. Build checking at the same time, including a duplicate-name failure control.
3. Add one restricted live formula and native scratch edit traces. Demonstrate an owner editing and restarting the destination after disabling source and inference access.
4. Add the single-writer journal and exercise interruption, ambiguous effects, and stale candidates. Keep all writes scoped to new documents.
5. Add gap-directed permitted reads and the small witness checker. Separate modeled results from any native claim.
6. Run the fixed 10M-token campaign and held-out comparison. Expand scope only after useful measured yield.

Revisit the module boundaries if the checker needs the compiler's semantic internals. Narrow or replace the formula and evidence types if most supported features require exceptions. Consider a shared representation only after independently implemented routes establish the same verified semantics.

## Evidence at the proposal review

On 2026-12-05, Notion and Grist documentation supported the proposed route. Account access, capture completeness, source-native edit traces, destination isolation, formula compatibility, crash recovery, performance, and native loss witnesses had not been verified.

The Rust runtime, SQLite journal, direct route, and module boundaries were proposed design choices. Implementation and deployment were subsequent work. Later implementation and verification records are listed in the [documentation index](README.md).
