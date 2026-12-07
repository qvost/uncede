# Independent checking

This crate depends on artifact envelopes and ordinary HTTP/JSON libraries. It does not depend on capture or migration and does not import their source interpretation, formula lowering, or expected answers.

`freeze(&ObjectStore, &Digest)` interprets retained Notion response bodies and returns the complete first-route `BehaviorContract`. `evaluate(EvaluateRequest)` regenerates that inventory, validates candidate dependencies, reads actual Grist records and metadata, and returns an `EvaluatedCandidate` with private fields. Only checking constructs its overall verdict. Saved serialized labels cannot be deserialized into an admitted evaluation. Rerun evaluation to check a current candidate.

The fixed inventory includes source scope, actual destination access and state consistency, table/record identity coverage, every observed property, native formula metadata, and the selected edit sequences. Unsupported features and missing observations remain findings. Checking does not accept a reduced contract that drops inconvenient obligations.

Identity maps are claims. Checking tests their uniqueness, complete captured/actual row coverage, actual typed values, target table metadata, and reference row identities. A copied source-ID label is insufficient. Two same-name records with distinguishable fields must remain distinct and correctly referenced.

Ordinary evaluation performs destination reads only. `GristReadConnection` keeps its token runtime-only, disables redirects, and requires HTTPS except on loopback. Read receipts store response-body digests and safe request paths without credentials. Access checks independently interpret the current profile, direct roles, capped inherited roles, anonymous/everyone access, and restricted personal permission responses. Deployment administrators remain an explicit trust assumption.

Native document state and permission responses are observed before and after the bounded destination read interval. An unavailable state binding, unreadable access data, or detected change cannot produce a checked verdict. A known mismatch and an observation failure receive different findings.

Formula snapshots compare typed observed values. An actual scalar constant can agree with the initial formula result while failing the executable-formula metadata requirement. The first doubling fragment requires a native Numeric result column to inherit its output-type evidence. A numeric-looking string is never treated as a number. Live metadata alone does not establish the declared edit behavior.

JSON numeric lexemes are retained with arbitrary precision and compared as exact decimal values. Integer `14` and decimal `14.0` agree. Distinct large integers, including adjacent values beyond binary64's exact integer range, do not become equal through float conversion. This comparison is authored in checking and imports no migration helper.

Edit matches require a native capture, an applicable recorded native source trace bound to that exact capture and obligation, the exact frozen step sequence, independently interpreted successful source edit/query responses, and an explicit disposable destination grant. Missing evidence remains unresolved. Native provenance and separate admission are trusted inputs. Origin tags and hashes cannot authenticate vendor responses.

Trace admission checks exact PATCH property values and reference targets, captured record and target scope, matching API versions, one receipt bound to each obligation and step, and monotonic observation times after capture. A full edit response must confirm its page, parent data source, and declared property update. A plausible response cannot compensate for a request that changed a different value or property.

An explicit disposable destination grant can also run frozen sequences when native source trace evidence is missing, synthetic, or inapplicable. Checking retains the actual destination responses, query values, edit requests, restoration results, and state receipts. The finding remains unresolved and says `destination observation only, source comparison unavailable`. These observations never become native source answers or establish source equivalence. Execution or restoration failures also retain their trace receipt in the unresolved finding.

`DisposableDestinationSession::authorize_copy` accepts an explicitly named existing copy and performs reads to verify that it differs from the user's candidate identity, is owner-restricted, and matches actual candidate data/schema. It requires no source write connection. Probe execution validates the identity correspondence, runs the bounded native destination sequence, retains receipts, restores the copy, and checks both data and action-history changes. A freshly read cell that already equals the declared edit is recorded as a skipped no-op and receives no PATCH or undo entry. Restoration also rereads each affected cell and patches only changed values. Every submitted changed write must be accounted for in native action history. Unexpected history transitions remain unresolved. The original candidate is never the write target.

The standalone binary accepts artifact digests or reference-file paths:

```sh
exitcheck --store runs/team --capture CAPTURE_DIGEST --candidate CANDIDATE_DIGEST
```

Credentials come from the runtime environment variable named by `--token-env`, which defaults to `GRIST_API_KEY`. `--source-trace` supplies recorded evidence and grants no write authority. `--probe-copy` explicitly authorizes writes to the named disposable destination copy after validation. Exit codes are 0 for checked, 2 for partial, and 1 for an operational or artifact error.

`cargo test -p uncede-check` exercises independently authored source bodies and a controlled HTTP responder. Those checks establish interpreter and checker behavior on controlled inputs. They are not native Notion/Grist integration, deployed access verification, or proof that the disposable write protocol works against a released Grist server. Native source evidence and real-server execution remain necessary for those claims.
