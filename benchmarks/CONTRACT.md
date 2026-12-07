# Proposed first-route benchmark

This is an independently authored development contract for Uncede's first route. It is preview material for implementation review. No Uncede migration or native Notion/Grist benchmark has run through this contract.

## Decision

Use one fixed inventory with separate preservation, gap-reporting, checker, recovery, offline-use, and isolation results. Do not combine them into a single weighted score. A large number of correct title copies must not hide a broken customer reference.

The initial suite is deliberately small. Every workspace has two to four customers and one to eight tasks. Formula boundaries are a table of literal inputs and expected outputs. They require no shared evaluator. The performance workloads are separate and must never inflate semantic coverage counts.

`suite.json` is a machine-readable scenario and assertion contract. `seed-workspace.json` is a synthetic workspace recipe for a fixture adapter. Its aliases are benchmark names, not native Notion or Grist record IDs and not a migration input format. The future runner must retain actual identities in its receipts. `score.py` validates a runner's observations against literal assertions, checks evidence-file hashes, and counts every frozen case. It does not run a migration, implement formulas, authenticate observations, or establish native behavior on its own.

## Named execution path

An evaluator creates the controlled source using an independently maintained fixture adapter, observes its actual state, and records the source identity bindings. It freezes source observations, case expectations, and observation authority before invoking any candidate migrator. It independently observes the destination and performs only the edits authorized for the disposable destination. Finally it reads the candidate's report and compares both behavior and claims against the frozen inventory.

For the duplicate-customer case, both customers are named `Acme`. Their separate `Code` fields are `north` and `south`. Task T1 points to the `south` customer. The observer checks all retained fields and the actual reference target. A provenance label or migration-supplied identity map alone cannot satisfy this assertion. Renaming the `south` customer and then reassigning T1 to `north` provides additional executed evidence.

The formula control starts at 3 and 6. A destination formula of `Estimate + 3` passes that snapshot but must fail the edit to 7. A copied constant 6 must fail the same edit. These two defects are separate mechanisms and remain separate controls. The suite checks both integer-domain endpoints as numbers. The sibling Grist preview retained a real engine counterexample where an `Int` formula column returned numeric-looking text at the lower endpoint. That observation motivates the type-sensitive control; it does not establish cross-product compatibility. See `../grist/evidence/int-output-counterexample.json` and its pinned upstream build.

## Evidence classes

| Class | What it can establish |
| --- | --- |
| `synthetic_control` | Behavior of adapters and reporting on authored fixture payloads or an HTTP test double |
| `hybrid` | Actual Grist behavior combined with a synthetic or recorded source input |
| `native` | Executed source and destination evidence for the stated scenario, product versions, fixture identities, and observation dates |

A native source trace for one fixture does not establish a customer's own edit behavior. A replayed HTTP response does not become a new native observation. A native Grist engine experiment must name that engine and must not claim that it exercised the REST server, browser UI, persistence layer, or access controls unless it actually did.

The manifest names the evidence kinds needed for each case. An executed assertion can pass a protocol check while remaining unqualified for a native result. Missing native access is `unavailable`, stays in the fixed denominator, and blocks a release claim that requires that evidence. A file hash establishes byte identity only. A trusted evaluator must review provenance and admission separately before setting a run's evidence class to `native`.

The runner must own the observation and evidence directory. The migrator must not supply expected answers, author observer receipts, or replace the contract. A local shared-user preview does not enforce an adversarial isolation boundary. A release evaluator needs process/filesystem isolation and a separate admission decision. The scorer is a receipt checker, not that isolation boundary.

## Required results

Every declared case produces one row. `unavailable`, `failed`, and missing cases count as unpassed. Duplicate or unknown case IDs reject the result bundle. Every obligation remains in the report, including unsupported and unresolved behavior. The observer records exact candidate document identity and the before/after state binding for each trace. Concurrent changes invalidate the applicable result.

Preservation is the count of matched, evidence-qualified in-scope assertions over the fixed in-scope denominator, shown by behavior family. Gap-reporting accuracy is separate. An honest unresolved finding on a missing observation passes gap reporting and contributes no preservation credit.

Silent loss means the system reported an obligation as preserved while the independent evaluator has an admitted counterexample to that same obligation and evaluated state. Report the count over both known-broken obligations and reported-preserved obligations. Keep confidence intervals and sample size visible when estimating rates. Missing evidence can make a preservation claim unjustified without proving an actual loss; report those unsupported matches separately.

Checker sensitivity is the count of known-broken mutants that produce the required `changed` finding over all applicable known-broken mutants. Returning `unresolved` can be safe but is not a detected behavioral counterexample. Count false alarms on independently correct controls. A checker that rejects everything cannot pass both controls.

Recovery correctness requires the intended records, references, formulas, candidate identity, and exact row counts after restart. A safe stop with a retained candidate identity passes the safety case for an irreconcilable effect. It earns no automatic-recovery credit. A timed-out write must be injected after the remote effect commits, with the response suppressed. Killing the process before the request is sent exercises a different failure.

Offline-use cases deny Notion, LLM providers, and Shaligram services at the process/network boundary. Removing environment variables alone does not establish the denial. Retain the denial policy and attempted-egress evidence. Backup restoration uses a fresh destination directory/instance, retains only the declared backup package, and withholds the original journal. Record separately whether the backup includes evidence required to recheck historical claims.

Isolation cases must check effective destination access before the first sensitive write, then confirm it at the evaluated state. Application-owner restriction and deployment-administrator trust are separate statements. An engine-only run cannot satisfy an access-control case.

## Result bundle protocol

Run `python3 score.py --help` for the exact command. The runner emits one JSON object with `format_version`, `suite_sha256`, `system`, `evidence_class`, and `cases`. `system` includes a name and immutable build identifier. Each case row includes `id`, `status`, `observations`, `evidence`, `elapsed_ns`, and `errors`. Evidence entries include a relative `path`, `sha256`, and `kind`. The scorer requires evidence to remain under the supplied evidence directory.

Each `assertions` entry in the suite reads a JSON Pointer from that row's `observations` and compares it to the literal `equals` value. JSON numbers compare exactly, so `14` and `14.0` agree. Numeric-looking text and booleans never count as numbers. Object ordering is irrelevant. Arrays preserve order unless a case explicitly asks the runner to provide a sorted identity set. A missing pointer fails. The runner adapts actual product/report output to this small observation vocabulary. It must retain raw evidence explaining each adapted value.

For a correct reference case, an observation can contain `state.task.customer_code = "south"`. The raw receipt must still show actual table and row identities. For a gap case, an observation such as `findings.relation = "unresolved"` comes from the system's report, not an evaluator-invented replacement report.

The scorer prints protocol assertion counts, case counts by category, native-qualified case counts, incorrect preservation labels, and false alarms on expected matches. It also prints fixed-denominator match recall, detection of known-broken behavior, truthful unresolved findings, and unresolved findings on supported/broken controls. An always-unresolved checker gets zero positive match recall and zero detection of demonstrated broken behavior. These are development diagnostics. They are not a market ranking, a proof of complete equivalence, or an independently admitted native result.

## Baselines and matched information

| Baseline | Comparison purpose | Required controls |
| --- | --- | --- |
| Native export plus ordinary Grist importer, where applicable | Establish what existing import already retains | Same export, product builds, selected scope, ordinary documented import path, all repair effort recorded |
| Competent manual direct mapping | Compare against human route-specific work | Same permitted observations, explicit time budget, reviewed result, no access to hidden expectations |
| Deterministic conventional generation and differential checking | Measure the additional yield from agent research | Same execution and admission budget, same behavior inventory, distinct failure mechanisms deduplicated |
| Strong coding-agent implementation | Compare research/implementation assistance | Pinned model, prompts, tools, time/token budget, information access, and no held-out answers |

Export-only and augmented-read runs get separate tables. An augmented Uncede run cannot win an information-preservation comparison against an export-only baseline without disclosing the extra reads and access cost. If a baseline has no report, mark report metrics unavailable. Do not fabricate findings for it or describe missing report functionality as a measured silent-loss rate. Preservation can still be observed independently.

Tune each executable baseline as a competent operator would. State material import limits and manually performed repairs. If no comparable baseline was executed, report an Uncede conformance result only.

## Performance protocol

The first proposed claim is end-to-end latency and resource use for a fully checked migration of 100, 1,000, and 10,000 synthetic tasks with respectively 20, 200, and 2,000 customers on a pinned local Grist deployment. This is a proposed workload, not a measured claim. Keep captures byte-identical across systems and vary only record volume in the performance suite. Native Notion capture gets a separate small-workspace measurement because rate-limited remote traversal and local translation are different work.

Before timing, record OS, CPU count, load, memory, storage, tool builds, dataset digests, target build/configuration, process limits, cache policy, batch sizes, and observer code. Read the measurement script. Use release builds. Measure one unreported profiling run to identify the limiting resource. Record server requests, applied rows, bytes read/written, retries, timeouts, errors, and independent output checks so a fast rejected/no-op migration cannot win.

Use at least five measured runs per system and workload, interleaved by system. Use fresh destinations, identical cache policies, and the same network conditions. Record capture, assessment, write, checking/probing, backup, restoration, and total user-visible time separately. Include checker time in the checked-migration total. Report median and full range, peak RSS, artifact size, and work/error counters. A claim of superiority is inconclusive when a side is untuned, the limiting resource is unknown, errors are uncounted, work did not occur inside the timed region, or variation obscures the difference.

Do not run all workloads concurrently on this host. The parent observed 13 GiB free disk. Bound task-owned artifacts and retain only necessary evidence. Resource cleanup must not touch other agents' files or services.

## Hold-out and ranking discipline

These cases are visible to implementation agents and are public development cases. None is a clean held-out evaluation. A later evaluator must author distinct workspace structures and edit families, freeze their manifest before candidate generation, restrict campaign access to expectations, and record contamination. Random rows from this seed do not produce independent behavioral hold-out coverage.

A credible comparative claim names the route, scope, versions, observation dates, information access, systems compared, sample size, budgets, and metrics. An independently reproduced first-place result in that named benchmark would support only that benchmark claim. This suite cannot establish that Uncede is number one among all migration products or all workspace behaviors.

## Material design objections

1. Destination-only probing needs an authority type that does not require source write access. Existing admitted, applicable source traces and a destination scratch grant should be sufficient inputs for a replay. The benchmark must not silently generalize unrelated native fixture evidence to a customer candidate.
2. The checker should own the preservation verdict as well as per-obligation findings. A private `Checked` constructor inside Migration still leaves Migration responsible for the final success predicate.
3. Backup package contents and restoration ownership need an explicit interface and clean-restore acceptance step. Ordinary Grist export availability alone is insufficient evidence for the product's promised portable backup.
4. Destination state consistency needs an implemented read protocol. A revision/history marker cannot silently stand in for unchanged access controls or environment. Mixed-state reads cannot support one successful evaluated state.
5. Recovery needs route-specific evidence for an applied write with a missing response. The benchmark must separately measure safe stops and automatic completion.
6. Projection omissions and explicit incomplete enumeration markers must remain gaps even if a response has no next page. The retained sibling Notion investigation and source snapshots support these controls for its inspected API 2026-12-01. Those are documentation bindings, not executed native fixture results. See `../notion/findings.md`, `../notion/sources/query-a-data-source.md`, and `../notion/sources/index.json`.
7. Redacting opaque cursor/session metadata may be required for safe artifact retention. Disclose the transformation. A redacted transcript cannot establish native byte-equality for a loss witness. This is a disclosure control, not a first-route information-loss proof.

## Current verification

Only the scorer's own protocol checks and literal-assertion arithmetic may be exercised in this preview. No implementation, native migration, native edit trace, recovery experiment, restored Grist document, comparative baseline, performance run, or held-out evaluation is established by these files.
