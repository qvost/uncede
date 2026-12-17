# Destination workflow with CLI network denial

`offline_destination.py` runs the compiled Uncede CLI in an unprivileged Bubblewrap network namespace. It checks the copied portable backup, imports a new native Grist document, independently checks its captured data, and edits the restored destination. The script uses Python's standard library, `bwrap`, and `iproute2`.

The namespace has only loopback. The worker records interface, address, route, and namespace facts. It also attempts a real TCP connection to `1.1.1.1:443` and requires failure. The CLI and loopback HTTP bridge inherit only `PATH`, `LANG`, and the runtime `GRIST_API_KEY`. No source or LLM credential is passed to them.

The loopback bridge connects through a private AF_UNIX socket to a host forwarder. That forwarder has one fixed Grist origin, selected once from runtime `GRIST_URL`. Requests cannot select another origin. It admits only the profile route, the explicitly selected workspace's access/import routes, and specified routes for documents newly imported by this run. Those document routes include native `force-reload`. It denies arbitrary hosts, absolute external URLs, `CONNECT`, other workspaces, and every preexisting document, including attempts to reload one. The proof explicitly exercises these denials.

The host forwarder and native Grist backend remain outside the network namespace. The result establishes network denial for the CLI process tree while admitting the named destination through a restricted bridge. It does not establish network isolation of Grist itself. The read-only host mount also does not make this a sandbox for malicious software.

## Run

Build the CLI first. Supply `GRIST_URL` and `GRIST_API_KEY` through the parent process environment. Do not put a credential in arguments, shell history, or a file.

```sh
python3 tools/offline_destination.py \
  --backup .uncede-work/integration/portable-backup \
  --workspace 5 \
  --cli target/debug/uncede \
  --out .uncede-work/offline-proof
```

The output directory must be new. `--workspace` is required and must name the explicitly authorized owner-only disposable workspace. The local release preparation uses workspace `5`; historical workspace `4` is not authorized for new writes. For another fixture, supply its authorized positive workspace ID. The backup must be the native Customers/Tasks portable fixture with its original captured values. The script creates, reloads, and edits one imported document. It preserves all preexisting documents and the original portable backup.

Pass `--layout path/to/layout.json` for a capture with different identities. The JSON object must contain exactly these keys, each with a nonempty string of at most 256 characters. The two data-source identities must differ. Extra, missing, and duplicate keys are rejected.

```json
{
  "customers_data_source": "10000000-0000-4000-8000-000000000001",
  "tasks_data_source": "10000000-0000-4000-8000-000000000002",
  "customer_id": "30000000-0000-4000-8000-000000000002",
  "task_id": "40000000-0000-4000-8000-000000000001",
  "customer_title_property": "title",
  "task_estimate_property": "estM",
  "task_customer_property": "cust",
  "task_formula_property": "calc"
}
```

These values are the historical synthetic fixture defaults when `--layout` is absent. For a native capture, derive the identities from the retained raw capture and setup receipts. `customer_id` names the second duplicate-name customer. The layout only resolves source identities through the candidate mappings. It does not supply source outcomes or interpret formulas. The parent process validates and copies the layout into the private output directory and records both the input-file and private-copy SHA-256 values. The worker verifies the private copy before using it.

The workflow runs `inspect`, `restore`, and `check` as fresh CLI processes inside the namespace. It retains the source provenance recorded in the portable capture. Source edit equivalence stays unresolved because this workflow supplies no native source trace. It calls native `POST /api/docs/{new-document}/force-reload`, then reads both tables again before editing. That route closes the selected document, which reopens on demand for the fresh native reads. This is a document reload, not a restart of the Grist server process.

It then changes native Estimate to `7`, requires the numeric native formula result `14`, renames the second duplicate-name customer, and verifies that the task still references that exact native row. These are fixed destination controls. They do not establish captured native source outcomes. Historical proof directories retain their original `11` to `22` control and are not changed by this tool update.

## Evidence and limits

`run.json` records executable and layout hashes, the nonsecret Bubblewrap command, inherited environment names, and the exact process boundary. `namespace/network.json` records actual network facts and the failed TCP connection. `namespace/reload.json` binds the document reload to its subsequent native reads. Host and namespace receipt directories retain sanitized request/response bodies or binary hashes, explicit bridge denials, CLI outputs, and assertion results. `portable-files.json` records the copied file hashes. Credentials are excluded from arguments and receipt headers and redacted if echoed in response text.

`host/documents.json` lists only imports admitted during this run. Both bridges close on exit and the private Unix socket is removed. A successful run leaves its imported document available for independent inspection. A failed run retains its evidence and any import identity already received, then exits nonzero. No native Notion equivalence, Grist server network isolation, performance comparison, or benchmark ranking follows from this proof.

The parent must operate this workflow against the actual native Grist service. Syntax and help checks alone do not establish that the host supports unprivileged namespaces or that the native restore/edit workflow passes.

For a complete managed backend restart, run `offline_restart.py` with the same backup, CLI, layout, output and explicit `--workspace`, plus the current `--session` and stable harness `--owner-pid`. It refuses shared or retained fixture ownership, observes old process identities and listener shutdown, then verifies the restarted native data, schema, access and history before the isolated worker edits the restored document. Historical restart receipts retain their original scope.
