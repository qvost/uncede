# Native destination integration

`native_integration.py` drives the compiled Uncede CLI and a real self-hosted Grist server. It uses Python's standard library.

The input is the explicitly synthetic Customers/Tasks capture in `crates/capture/tests/fixtures`. The destination requests use the actual native API. Passing this workflow does not establish native Notion compatibility, source edit behavior, or benchmark leadership. Separate retained-Notion-trace controls in `tools/native_source_controls.py`, documented in [native source controls](README-source-controls.md), cover five paired cases including `plus-three-formula` and `display-text-reference`. The `release10` `source-controls-05` run passed `74` assertions across `10` documents using the retained 15-observation native Notion capture, with `display-text-reference` evaluated as a structural missing-`Ref:` disproof rather than an executed edit sequence.

## Run the workflow

The server must already run with an API credential and a dedicated, disposable workspace restricted to that credential's owner. The script creates new uniquely named documents through Uncede. It never deletes documents or modifies an existing fixture document.

Build the CLI with `cargo build -p uncede-cli`. Supply `GRIST_URL` and `GRIST_API_KEY` through the runtime environment, then run:

```sh
python3 tools/native_integration.py --workspace 5
```

Workspace `5` is the authorized local release fixture. Historical workspace `4` is not authorized for new writes. For another local fixture, pass its explicitly authorized owner-only disposable workspace ID. The script does not discover or select a workspace for you.

`--cli` selects a compiled CLI. `--out` selects a new evidence directory. `--case` selects one case. The default runs the four row, edit, and restoration cases plus six creation recovery controls.

`uncede` and standalone `exitcheck` write compact single-line JSON on `stdout` by default, with global `--pretty` available before or after the subcommand for indented output. Both serialize typed structs in field declaration order and stream through a 64 KiB buffer, so a stdout write or flush error exits `1` and can leave partial stdout, without changing persisted CAS object or `.ref` digests. `native_integration.py` checks CLI exit codes and parses `stdout` as JSON. Checker reporting fixes for `G06`, `G08`, and `D01` also change regenerated `BehaviorContract` digests for affected captures, so reassess affected older captures against current builds while preserving historical `release09` evidence and binaries untouched.

Credentials remain in the runtime environment and request headers. They do not appear in arguments, evidence files, or logs. The script removes common source and LLM API environment variables from CLI subprocesses. That removal does not prove network denial.

## Cases

The roundtrip case checks native rows, reference identities, column metadata, and formula results. It renames and reassigns the referenced customer, changes the estimate from `3` to `7`, and checks `14`. It also checks both signed 32-bit endpoints, `-1`, and `0` with a native `Numeric` formula column.

The workflow publishes a native `.grist` file and its portable evidence directory. It copies that directory, makes the original input paths unavailable, and restores through a fresh CLI process into a new document. The restored state must match independent native reads. A subsequent edit must recalculate `11` to `22`.

The recovery case forwards a real action bundle containing a customer row insertion to Grist, retains its successful native response, and discards that response before the CLI sees it. The trigger inspects every action in the bundle. A second CLI process resumes the same journal through the same proxy. The workflow checks stable candidate identity, one document creation, one row insertion, and no duplicate rows.

The owner-edit case makes a native edit after the lost insertion response. Restart must stop and preserve the owner's value.

The reference-race case injects a native reference edit immediately before the migration's conditional reference action. The migration must stop, preserve the edit, and send no second conditional write on restart.

The `creation-recovery` control discards a successful native create response. A new CLI process must identify that same primary document through the actual alias API, finish the migration, and retain a working reference and formula. A separate workspace inventory must show exactly one new document. The proxy checks the durable journal intent and matching alias and marker before it forwards the create request.

The `creation-unresolved` control also discards every successful matching alias response. It retains the actual native success receipts. Restart must leave the identity unresolved and send no second create request. The `creation-owner-edit`, `creation-marker-change`, and `creation-alias-change` controls change the new document before restart. Recovery must stop without changing that document's data, schema, marker, active alias, or native history.

The `creation-owner-history` control adds and removes a table before restart. Its data and schema must again match the initial empty document while its native history differs. Recovery must reject that history and preserve the restored state.

Aliases and markers are mutable metadata. These controls assume no other person or process copies the run marker to another document or reassigns its alias during migration or recovery. Owner-only access does not prove that assumption. Without the lost primary ID, a copied marker and reassigned alias can make a pristine replacement indistinguishable from the original. The controls establish no server idempotency guarantee. Ambiguous backup import remains a separate safe stop.

The fault proxies bind an ephemeral loopback port. They accept only the dedicated workspace routes, their own new primary document routes, and reads of the exact alias in their create request. Alias requests reach the native server without rewriting. Each proxy closes when its case ends, including on failure. They are test fixtures within the workflow process, not retained development servers.

## Retained evidence

Each run writes a new private directory under `.uncede-work/native-proof` unless `--out` overrides that path.

- `run.json` records evidence scope, executable hashes, and limitations.
- `receipts` retains sanitized CLI output and native response bodies, raw response hashes, request bodies, action receipts, and fault events.
- `assertions.json` records each expected and actual value with supporting receipt paths.
- `documents.json` lists only documents created by the workflow.
- `portable-files.json` records every file hash in the copied portable backup.
- `result.json` records success or the first failure without promoting synthetic source evidence.

The created documents remain available for inspection. A failed run retains its artifacts and document identities. Rerunning the workflow creates a new isolated test run.
