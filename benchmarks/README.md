# First-route development benchmark

This runner compares Uncede, a reviewed manual mapping recipe, and a CSV snapshot route on one identical synthetic input. When an authorized Grist runtime is supplied, it executes real REST writes, reads, reference edits, and formula edits in newly created disposable documents. Passing `--native-source-run` also supplies an existing retained native Customers and Tasks run for Uncede's native trace and stale-grant controls while keeping source API access disabled.

The public contract has 39 cases and 92 assertions. `suite.json`, `score.py`, `self_check.py`, `seed-workspace.json`, and `CONTRACT.md` are byte-identical copies of the preflight review. `provenance.json` pins their hashes. The original contract describes proposed work, so its historical verification section must not be read as the current run result.

## Run

Build Uncede and the `uncede-check` helper examples, then invoke the runner with your existing owner-restricted workspace explicitly selected. Grist credentials enter only through the current process environment.

```sh
cargo build --locked --release --workspace
cargo build --locked --release --package uncede-check --examples

python3 benchmarks/run.py \
  --cli target/release/uncede \
  --inventory-validator target/release/examples/validate_inventory \
  --stale-probe-driver target/release/examples/stale_probe \
  --workspace <your-workspace> \
  --out .uncede-work/benchmark-runs/example \
  --systems uncede,manual-native,csv-frozen \
  --native-source-run <retained-native-source-run> \
  --execute-disposable

python3 -B benchmarks/verify.py .uncede-work/benchmark-runs/example
```

`GRIST_URL` must use HTTPS or loopback HTTP and contain no credentials, query, or fragment. `GRIST_API_KEY` supplies the runtime token. Do not pass a token on the command line. The runner never reads credential files, prints authorization headers, or copies secrets into results. It rejects redirects and disables ambient HTTP proxies for observer calls.

Select your own authorized owner-restricted workspace via `--workspace <your-workspace>`. Clean offline restore (`O02`) and full managed backend restart (`O01`) run only when `--workspace 4` is explicitly selected and authorized in that deployment, and `O01` additionally requires passing both `--restart-session <your-session>` and `--restart-owner-pid <your-owner-pid>` together. `--inventory-validator` (checked before any `UNCEDE_INVENTORY_VALIDATOR` fallback) and `--stale-probe-driver` package verified helper copies under the output `tool` directory and verify helper digests. `--native-source-run` feeds retained native captures and admitted traces without contacting any Notion or inference API.

The runner checks effective workspace access before creation and effective document access before fixture writes and observations. It refuses writes to pre-existing documents. New synthetic fixture documents remain available for inspection; cleanup targets only run-owned IDs or managed runtime sessions. Without both runtime environment variables and `--execute-disposable`, the runner executes local capture import and integrity checks only and emits an honest unavailable native result with the full denominator. The output directory must be a fresh child of `.uncede-work/benchmark-runs`.

## Equal inputs and baselines

The capture fixture and the frozen benchmark seed differ. The capture fixture has a Notes property, no Code property, and different Active values. Before invoking any route, the runner authors a synthetic benchmark fixture that adds Code and assigns the seed's Active values. It retains the original source structure, record identities, relation target, and formula syntax. All systems receive the same resulting bytes. The input manifest, content-addressed bodies, and derivation are retained in the run.

`manual-native` independently reads the raw fixture, reconstructs identity mappings, creates native Grist references, and creates the reviewed Numeric formula `$Estimate * 2`. It allocates rows in reverse source-identity order and does not use Uncede's plan or source decoder. This is an executable reviewed manual recipe. It does not measure a person's repair time.

`csv-frozen` exports the same observations through stdlib CSV, reads them back, and populates typed Grist columns. It retains source IDs and typed snapshot values. The relation remains source-ID text and the formula remains its observed value. This is a disclosed CSV snapshot route, not a claim to have exercised Grist's ordinary CSV importer. The native mapping baseline supplies the competent semantic repair comparison.

Both baselines perform native destination migration steps on the identical synthetic fixture, and neither receives `--native-source-run` or implements a preservation report. Their report metrics remain unavailable, and the unchanged scorer intentionally exits `1` when fewer than all 39 cases pass. Missing reports and low baseline protocol totals are not measured silent loss or proof of absent native behavior. Information asymmetry must be disclosed whenever Uncede runs with `--native-source-run` while baselines run without preservation reports.

## Executed checks

The runner executes the `P01` snapshot, synthetic `P02` rename, `P03` reassignment, `P04` five literal formula edits, and Uncede's `R04` repeated migration. It executes synthetic `M01` wrong-reference, `M02` merged-customer, `M03` display-text reference, `M04` frozen-formula, and `M05` plus-three formula controls. A separate numeric-text control changes the formula column to native Text and checks that the output after setting the estimate to `7` is the number `14` rather than the text `"14"`. Every destination mutation retains the native response and resulting snapshot, and restores the initial values and column definitions afterward.

The first historical run attempted the numeric-text control in a Numeric column. Grist coerced `str($Estimate * 2)` back to a JSON number, so that attempt did not inject the intended fault. `prior-controls.json` records those earlier measurements and integrity links. Changing the injected column to Text fixes the mutant mechanism while keeping the frozen typed expected value unchanged.

Uncede-only artifact controls execute `V03` tampered capture, `M06` swapped candidate correspondence, `M07` a naked native trace tag without observations, `R06` changed rule dependency, and `O03` a corrupted native backup payload. Mutated candidate and dependency manifests use copied run directories. The backup corruption check exports a valid native backup first, changes the declared CAS blob without resealing, then observes rejection before candidate creation or a new destination document. Destination snapshots and native action heads verify that rejection controls do not apply row changes.

`V01`, `R05`, and `R07` exercise operational CLI and proxy controls on run-owned documents. `V01` submits authored malformed and nonfinite payload fixtures through an instrumented loopback proxy and verifies zero destination mutation attempts on rejection. `R05` and `R07` exercise concurrent actor edits and interrupted checking behavior with full request and snapshot receipts.

`A01` and `A02` run real destination permission failure controls on fresh empty run-owned documents before importing any synthetic rows. `A01` issues an anonymous access grant (`anon@getgrist.com`), verifies blocking before sensitive row writes, and revokes the temporary grant before returning. `A02` suppresses the native permission response after retaining the genuine permission receipt and verifies safe blocking with zero sensitive row writes.

`V02` exercises the packaged `validate_inventory` binary (whose digest is verified before and after execution against ambient overrides) on duplicate, omitted, and unknown obligation ID submissions against a fresh frozen contract. That example validates obligation ID coverage only; it never admits saved verdicts or constructs an `EvaluatedCandidate`.

`G01` imports a synthetic capture with a literal `null` `Estimate` operand and an authored synthetic formula result `0` (disclosed as synthetic and not Notion empty-value semantics), passes `--materialize-unsupported-formulas` to `assess`, migrates a run-owned destination, and verifies `Materialized` numeric output `0` while keeping the `EditTrace` obligation `Unresolved`.

`P05` imports a reversed customer query fixture, passes `--destination-row-order reverse-source-id` to `assess`, migrates a separate document, and compares it against the default `source-id` allocation. The observer verifies permuted destination customer row IDs, an updated native task reference pointing to the right customer row, identical logical customer and task state, and a matched identity finding.

`R01`, `R02`, and `R03` run through a scoped loopback fault proxy that admits metadata and access reads for the selected workspace, creation route, new document, and exact alias metadata reads derived from the successful create request. It sends aliases unchanged, never substituting primary document IDs, and decodes and re-encodes native JSON without claiming byte-identical forwarding or a forced process kill. `R01` drops a successful customer-row response stream, waits for process exit, and resumes via the SQLite journal. `R02` drops the create response and verifies alias adoption against exact request artifacts and scope, active-alias, ownership, and pristine-state checks. `R03` suppresses both create and matching alias-lookup responses so resume stops cleanly with zero blind duplicate creates.

`G02`, `G03`, `G04`, `G05`, `G09`, and `G10` submit six derived source-gap captures through `capture import` and `assess`: missing operand rows (`G02`), 404 linked customer reads (`G03`), missing relation pagination receipt (`G04`), conflicting schemas (`G05`), title-only query projection (`G09`), and incomplete processing with `has_more=false` (`G10`). `G07` supplies out-of-domain operands (`3.5` and `2147483648`), `G08` retains multi-target relation multiplicity with pagination gaps, and `G06` exercises `prop("Estimate") + 3` with explicit `--materialize-unsupported-formulas`.

When `--native-source-run` is supplied, the runner executes four native pairs with zero Notion or inference API calls: `healthy` (`P02`, `P03`, `P04`), `display-text` (`M03`, passing `--reference-rename "South renamed"` so `NegativeReferenceRenameAdmission` executes bounded rename, query, and restoration on a disposable copy while still returning `Changed` rather than `Matched`), `constant-six` (`M04`), and `plus-three` (`M05`). A shared `BoundedCas` cache enforces aggregate `2048`-object and `128 MiB` limits before opening each distinct object across capture and trace graphs, and every reachable destination CAS object is written through `Evidence.write` into normal `integrity.json`. Each pair uses a separate observer bounded to `2,000` requests; observer counters measure only observer calls and do not count CLI traffic.

When `--stale-probe-driver` (packaged `stale_probe`) and `--native-source-run` are supplied, `M08` runs a positive check on the disposable copy, sends an external native `PATCH` edit, verifies `evaluate` rejects the stale copy with zero probe writes (`Unresolved`), and restores the copy while recording that restoration is not a fresh positive evaluation.

`O02` runs clean offline restore when `--workspace 4` is explicitly selected and authorized. It exports a fresh portable backup, hides the entire original project checkout and SQLite journal inside a private tmpfs mount in an unprivileged Bubblewrap and `iproute2` loopback-only network namespace, verifies denied external TCP to `1.1.1.1:443`, restores via the Unix-socket host bridge, invokes native `force-reload`, checks captured data, sets Estimate to `7` expecting `14`, and renames the referenced customer. Host Grist and the bridge stay outside that CLI network namespace, and fresh native source equivalence remains unverified in offline restore.

`O01` executes last after native, stale, and clean offline restore controls (and before baseline routes) when `--workspace 4`, `--restart-session`, and `--restart-owner-pid` are supplied. It shuts down all old backend process identities and supervisor, confirms the old origin refuses connections (`ConnectionRefusedError`, `errno 111`), starts a fresh distinct backend process group, checks `9` equal native observation paths across `34` assertions with worker and CLI processes IP-isolated (`ENETUNREACH` on `1.1.1.1:443`), while keeping the host Grist server and lifecycle controller outside that namespace. The disposable Grist fixture uses trusted formulas with its Python sandbox disabled, which is not a production sandbox claim.

The observer always resolves actual Grist reference rows and reads referenced fields directly rather than accepting compiler correspondence labels as proof. Even when Uncede passes all `39` fixed development cases, the full bundle remains `hybrid` (`0 of 39` native-qualified cases) because most cases use synthetic inputs rather than full live native workspaces, and visible benchmark cases are development material rather than held-out evaluation or a comparative ranking.

## Evidence and interpretation

Each system writes `results.json`, the unchanged scorer's `score.json`, `measurements.json`, and an `integrity.json` file list. `summary.json` binds those files and has a separate SHA-256 file. The run retains exact CLI bytes, packaged helper examples, and benchmark implementation files. `verify.py` checks indexed file hashes, fixture bodies, the fixed denominator, and recomputed scores. Changing the benchmark source during execution invalidates the run.

HTTP receipts retain methods, relative paths, synthetic request bodies, statuses, response bodies, and elapsed times. CLI receipts retain exact arguments, exit codes, output, and elapsed times. Runtime credentials are redacted if echoed unexpectedly. Retained raw measurements are bounded. SHA-256 hashes establish byte identity and CAS closure integrity; they do not authenticate vendor provenance or establish an adversarial isolation boundary.

Elapsed times are diagnostic only. Benchmark runs do not establish comparative performance or market rankings, and baseline unavailable reports are not measured silent loss.

The scorer can be inspected without destination access:

```sh
python3 benchmarks/score.py
python3 benchmarks/self_check.py
```

`self_check.py` uses fabricated rows to check scoring logic. It does not execute Uncede or a native migration.
