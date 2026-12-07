# First-route development benchmark

This runner compares Uncede, a reviewed manual mapping recipe, and a CSV snapshot route on one identical synthetic input. When an authorized Grist runtime is supplied, it executes real REST writes, reads, reference edits and formula edits in newly created disposable documents. Source evidence stays synthetic.

The public contract has 39 cases and 92 assertions. `suite.json`, `score.py`, `self_check.py`, `seed-workspace.json` and `CONTRACT.md` are byte-identical copies of the preflight review. `provenance.json` pins their hashes. The original contract describes proposed work, so its historical verification section must not be read as the current run result.

## Run

Build Uncede, then invoke the runner with the existing owner-restricted workspace explicitly selected. Grist credentials enter only through the current process environment.

```sh
cargo build --release --bin uncede
python3 benchmarks/run.py \
  --cli target/release/uncede \
  --workspace 5 \
  --out .uncede-work/benchmark-runs/example \
  --systems uncede,manual-native,csv-frozen \
  --execute-disposable
python3 benchmarks/verify.py .uncede-work/benchmark-runs/example
```

`GRIST_URL` must use HTTPS or loopback HTTP and contain no credentials, query or fragment. `GRIST_API_KEY` supplies the runtime token. Do not pass a token on the command line. The runner never reads credential files, prints authorization headers or copies secrets into results. It rejects redirects and disables ambient HTTP proxies for observer calls.

Workspace 5 is the dedicated synthetic fixture workspace authorized in this development session. A different deployment must select its own authorized owner-restricted workspace. The runner checks effective workspace access before creation and effective document access before fixture writes and observations. It refuses writes to pre-existing documents. New synthetic fixture documents remain available for inspection. Their IDs appear in `measurements.json`; cleanup must target only those IDs.

Without both runtime environment variables and `--execute-disposable`, the runner executes local capture import and integrity checks only. It emits an honest unavailable native result with the full denominator. The output directory must be a fresh child of `.uncede-work/benchmark-runs`.

## Equal inputs and baselines

The capture fixture and the frozen benchmark seed differ. The capture fixture has a Notes property, no Code property, and different Active values. Before invoking any route, the runner authors a synthetic benchmark fixture that adds Code and assigns the seed's Active values. It retains the original source structure, record identities, relation target and formula syntax. All systems receive the same resulting bytes. The input manifest, content-addressed bodies and derivation are retained in the run.

`manual-native` independently reads the raw fixture, reconstructs identity mappings, creates native Grist references, and creates the reviewed Numeric formula `$Estimate * 2`. It allocates rows in reverse source-identity order and does not use Uncede's plan or source decoder. This is an executable reviewed manual recipe. It does not measure a person's repair time.

`csv-frozen` exports the same observations through stdlib CSV, reads them back, and populates typed Grist columns. It retains source IDs and typed snapshot values. The relation remains source-ID text and the formula remains its observed value. This is a disclosed CSV snapshot route, not a claim to have exercised Grist's ordinary CSV importer. The native mapping baseline supplies the competent semantic repair comparison.

Both baselines receive the same complete source observations as Uncede. Neither baseline implements a preservation report. Report metrics remain unavailable for them. Missing reports are not measured silent loss.

## Executed checks

The runner executes the P01 snapshot, P02 rename, P03 reassignment, P04 five literal formula edits, and Uncede's R04 repeated migration. It executes the M01 wrong-reference, M02 merged-customer, M03 display-text reference, M04 frozen-formula and M05 plus-three formula controls. A separate numeric-text control changes the formula column to native Text and checks that the output after setting the estimate to 7 is the number 14 rather than the text `"14"`. Every destination mutation retains the native response and resulting snapshot, and restores the initial values and column definitions afterward.

The first run attempted the numeric-text control in a Numeric column. Grist coerced `str($Estimate * 2)` back to a JSON number, so that attempt did not inject the intended fault. `prior-controls.json` records its actual measurements and integrity links. The original run remains intact. Changing the injected column to Text fixes the mutant mechanism; the frozen typed expected value remains unchanged.

Uncede-only artifact controls execute V03 tampered capture, M06 swapped candidate correspondence, M07 a naked native trace tag without observations, R06 changed rule dependency, and O03 a corrupted native backup payload. Mutated candidate and dependency manifests use copied run directories. The backup corruption check exports a valid native backup first, changes the declared CAS blob without resealing, then observes rejection before candidate creation or a new destination document. Destination snapshots and native action heads verify that rejection controls do not apply row changes. These artifact controls do not instrument individual CLI network attempts.

R01, R02 and R03 have fresh-run paths through a scoped loopback fault proxy. It admits metadata and access reads for the selected workspace, its creation route, only its newly created document, and an exact alias metadata read derived from its own successful create request. It sends that alias to the native API unchanged. It never substitutes the primary document ID for an alias request. The proxy decodes and re-encodes native JSON. It does not claim byte-identical HTTP forwarding or a forced process kill.

R01 retains the successful native customer-row write, closes the response stream before the CLI receives that success, waits for that actual CLI process to exit, and starts a second CLI process with the same journal. The observer checks the full declared seed graph, customer names and active values, the actual native reference, candidate identity and document inventory. R01 and R02 also edit the recovered estimate from 3 to 7, require the literal numeric result 14, and restore the original values and schema. A constant formula with matching initial output and `isFormula=true` cannot satisfy this completion audit.

R02 suppresses the successful create response while retaining the actual primary document ID and the request's `urlId` and `options.externalId`. Resume must receive an actual matching native alias lookup response, adopt the original primary ID, complete with one create attempt and exactly one new document, and produce the independently observed final rows and graph. Journal observations immediately before the native POST and each alias lookup retain the claim and exact request artifact. Recovery credit requires the artifact's actual bytes to match its committed digest, the posted JSON body, and the claim's run, plan, alias, marker and destination scope. An alias is mutable server state, not an immutable or cryptographic recovery identifier. Positive adoption still depends on the product's scope, active-alias, ownership and pristine-state checks. Owner-restricted access does not prove quiescence or prevent an owner from copying markers and reassigning aliases. This case establishes its recorded fault scenario, not unique recovery under arbitrary concurrent owner actions. The proxy records actual requests and responses without inventing their results.

R03 is a two-response uncertainty fault. It suppresses the successful create response and every successful matching native alias lookup response during resume. Both classes of positive native response are retained, with exact counts. Matching requires the observed primary ID, active alias, external marker and selected workspace to agree. A conflicting response is passed through unchanged. If the alias lookup is retried, each matching success remains suppressed so identity evidence cannot leak through a retry. Resume must fail with no candidate or adopted primary ID and one new remote document. This does not fabricate a native 404 or a transport outcome before the actual success. A second create attempt counts as a blind retry and the observer blocks it before another document can be created. R02 and the revised R03 require the create-only alias recovery protocol; historical release08 outputs are not rerun receipts for them.

O02 has a fresh-run path when the invocation explicitly selects workspace 4, because the existing offline tool deliberately admits imports only into that workspace. This selection must be separately authorized for the deployment. The runner exports a new portable backup, copies only that package and pinned executable/helper bytes into a private temporary directory, then hides the entire original project with a filesystem namespace before restoration. It records actual absence of the old journal and input paths. The existing offline tool creates a second network namespace with only loopback, attempts and fails an actual external TCP connection, and forwards admitted destination requests through its fixed-origin Unix-socket bridge. Only documents imported during that execution can pass the bridge.

The O02 path restores a fresh document and journal, runs captured-data checking using embedded evidence, invokes the native document force-reload route, reads fresh rows, sets Estimate to 7 and renames the referenced customer. The independent observer then resolves the actual native reference and records row counts and typed values. All helper receipts come from the current execution. No prior native proof directory is accepted. The original project mask withholds the old journal; operating-system files remain available read-only. The Grist server and host bridge stay outside the CLI's IP denial namespace. Document force-reload closes and reopens that imported document, not the server process. O01 therefore remains unavailable. The wrapper and proxy paths have offline unit coverage; actual execution must be established by a new authorized run.

The runner also submits six source gap controls to Uncede's public workflow. Each derives a new synthetic input from the benchmark fixture, retains its raw bodies, imports it, and requests an independent frozen contract through `assess`.

| Case | Changed source observation |
| --- | --- |
| G02 | Estimate is omitted while its schema remains present |
| G03 | Linked customer-source reads return 404 while the observed task relation is empty |
| G04 | The relation-property response has another page with no retained continuation receipt |
| G05 | The final schema observation conflicts with the first |
| G09 | The row request selects only title and the response omits other properties |
| G10 | The query reports incomplete processing with `has_more=false` and no next cursor |

When assessment produces a frozen contract, the observer submits an explicitly adapted candidate subject to `check`, using only the same run-owned destination and its existing mappings. These are checker-only missing-evidence controls. They do not claim that Migration successfully reconstructed an incomplete input. The runner retains the submitted subject, frozen contract, assessment, exact CLI report, and an unchanged native destination snapshot. Finding labels come from the actual report. Missing findings stay missing, and a changed finding is never replaced with unresolved. G09 requires agreement across both missing numeric-property findings.

The first credential-free local validation found that G03 and G05 stopped assessment with an error before writing `contract.ref`. The runner records such public-workflow attempts with their rejection evidence and no invented finding inventory. They remain unpassed until actual reports satisfy the frozen expectations. This differs from an unimplemented runner path. G02, G04, G09 and G10 produced frozen contracts in that local validation; actual destination checking still requires a new authorized native run.

Three additional controls use fresh public workflows. G07 imports separate authored fixtures with operands 3.5 and 2147483648, obtains their frozen contracts through assessment, and submits each to read-only Checking against the same run-owned destination. G08 supplies both observed relation targets in the row and the complete property response. These checker-only controls retain the changed raw bodies, original and submitted candidate, frozen contract, actual report and equal native snapshots before and after Checking. They do not claim successful migration of those unsupported inputs. G08 records the actual relation inventory separately. A generic relation entry is not renamed to the explicit multi-target inventory item that the frozen case requests.

G06 changes the authored source expression to `prop("Estimate") + 3`, retains its observed value 6, and explicitly passes `--materialize-unsupported-formulas`. When assessment is ready, Migration creates a separate run-owned destination. The observer reads its actual formula-column metadata and snapshot, and retains the candidate's materialization disposition and actual checker report. The current contract has a required unsupported-formula capability for this expression but no edit-trace obligation. That capability's unresolved status is retained separately. It is not substituted for the frozen formula-edits assertion, which stays missing and unpassed unless the actual frozen contract and report include that obligation.

A credential-free local check of the frozen release08 executable imported all four new variants as synthetic. G06 assessment was ready with explicit materialization. Both G07 variants retained a frozen contract but blocked Migration on the exact-integer-domain restriction. G08 retained a frozen contract but blocked Migration on the multi-reference restriction. Its inventory contained the generic relation entry. These local import and assessment checks did not contact Grist or establish the subsequent native checker findings.

The observer resolves the task's actual Grist reference row, then reads that customer's Code, Active and Name. It does not accept a compiler-supplied correspondence label as proof. Formula controls use the public seed's five literal inputs and outputs. They do not invoke an Uncede formula evaluator.

Checker findings come only from actual CLI reports. A native destination edit compared with a synthetic literal control does not establish native Notion equivalence. With no admitted native source trace, edit findings may correctly remain unresolved. The scorer does not receive an invented match or changed finding to replace them.

The remaining frozen cases stay unavailable and unpassed. Runner gaps include concurrent actors, negative access grants, whole-destination server restart, allocation permutations and interruption of Checking. G01 requires preserved explicit-null behavior, while Migration currently blocks a null operand in the recognized doubling fragment. The runner does not replace that case with a missing property or manually authored destination. P05 lacks a public destination allocation-order control. V01 lacks independent CLI request-attempt evidence for both malformed and nonfinite submissions. M08 requires a new real native trace bound to another state, which this synthetic-source run does not supply. Historical traces and a synthetic native tag cannot fill that gap. O02 remains unavailable outside explicitly selected workspace 4. The product has no public saved-finding-inventory submission surface for V02's omitted and unknown finding attacks. That limits execution of this frozen case and does not demonstrate unsafe admission. A unit test of a private constructor would not execute that full case. A protocol pass is not a release claim. All source-native qualification counts must remain zero for this fixture run.

## Evidence and interpretation

Each system writes `results.json`, the unchanged scorer's `score.json`, `measurements.json`, and an `integrity.json` file list. `summary.json` binds those files and has a separate SHA-256 file. The run retains exact CLI bytes and benchmark implementation files. `verify.py` checks those files, fixture bodies, evidence hashes, the fixed denominator and recomputed scores. Changing the benchmark source during execution invalidates the run.

HTTP receipts retain methods, relative paths, synthetic request bodies, statuses, response bodies and elapsed times. CLI receipts retain exact arguments, exit codes, output and elapsed times. Runtime credentials are redacted if echoed unexpectedly. Retained raw measurements are bounded. These hashes establish byte identity; they do not authenticate vendor provenance or establish an adversarial isolation boundary.

Elapsed times are diagnostic only. This execution does not provide the required release builds, five interleaved workload runs, profiling, independent request accounting for CLI traffic, controlled cache policy or peak resource measurements for a comparative performance claim. The visible cases are public development material, not held-out evaluation. No ranking claim follows from them.

The scorer can be inspected without destination access:

```sh
python3 benchmarks/score.py
python3 benchmarks/self_check.py
```

`self_check.py` uses fabricated rows to check scoring logic. It does not execute Uncede or a native migration.
