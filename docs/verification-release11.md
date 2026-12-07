# Release11 verification status

This record documents the accepted `release11` verification over baseline commit `ba7b1703894feee075444059a3f7f5b484922a50`. The sanitized machine-readable record is [verification-release11.json](verification-release11.json). Historical records remain untouched in [verification-release10.md](verification-release10.md), [verification-release10.json](verification-release10.json), and [verification.md](verification.md).

Raw native captures, `.uncede-work` private artifacts, runtime state, credentials, and compiled binaries are not committed. Local paths and SHA-256 digests identify retained evidence without exposing source UUIDs, destination document IDs, host PIDs, session IDs, or local ports. Reproducing any native or benchmark run requires your own authorized disposable scope and fresh output paths.

## Accepted snapshot and final evidence

All `205` tracked and untracked files in `.uncede-work/completion-11/review-snapshot-02.json` (`62978ed66380e55980b267dd2bfb84dea7b0791d2fb0a49c7601578b00556928`, `previous_snapshot_sha256` `b50666b6c9e4a5bee925e44d65009fd3f9979115211eb4830086575b060d022e`, `working_files_sha256` `8c795278da3821a5f5e18a0cc9bc897f3488af7c886445445fce730d4d0f272d`) stayed unchanged throughout the final builds and benchmark execution.

Authoritative acceptance evidence is recorded in `.uncede-work/completion-11/final-evidence-01.json` (`fc5b30defcf29f596ad6a4721208a1be3a08040f86fafe46994b7db143ceca51`), supplemented by per-pair observer counts in `.uncede-work/completion-11/final-evidence-addendum-01.json` (`65fe6b99c3400f5f9c8ec079b4ed82ebf7c25913ce68a43c00de49fbac5bcef1`). Execution launch and result receipts are in `.uncede-work/completion-11/final-execution-01/launch.json` (`cd2f2c5e78dbc0b9736bf8f5f5b3568b72d7a8fb607411c083fd0102394e724b`) and `.uncede-work/completion-11/final-execution-01/result.json` (`546a498e1ef578232de5b3432c95fd0df48cd31dfa3b4cf3ff261a815cb31e68`).

## Binaries, workspace checks, and standalone checker

Final immutable binaries were built in `.uncede-work/completion-11/final-tools-01/result.json` (`e20d82b927e8f9bfef21477190807005d530a4e61fa895557e64915371ece13b`, command receipts in `.uncede-work/completion-11/final-tools-01/commands.json` `21eab492e260e91b41752ee886b88fee432e71f86e4927d48561fe003666de36`) alongside the physical standalone checker build in `.uncede-work/completion-11/standalone-checker-01/result.json` (`cb9edc2189850c3996924c3e494ee96f68dd16c6fbe6698369376cded10553aa`).

| Artifact | Bytes | SHA-256 | Build scope |
| --- | --- | --- | --- |
| `uncede` | `10230072` | `da158e535b7c3bfd3609509acb1bf6260896c19d111432651d52b18bb40dd3f9` | Locked workspace release |
| `examples/validate_inventory` | `653576` | `490493d8be1dab3a6361f46df93ac05126261f8cf4b2cfffd97623af37104d26` | Locked `uncede-check` example |
| `examples/stale_probe` | `5608896` | `ad024e9353c762a872e2060483cfda10c27febf1006035de0463ad2a2011b9cc` | Locked `uncede-check` example |
| `exitcheck` | `5501752` | `9c8568f7f17da1bcc2b2eb37bbf0c839b983d20c49f384e361d47e6df7056d58` | Physical standalone checker |

The standalone `exitcheck` build used `18` source files from `uncede-artifact` and `uncede-check` only, `154` dependency packages, and standalone lock SHA-256 `7f0cc86ab4221df5373629e73f6b7fb10ce67806fc3a99b172c2bf79bb816cf8`. Compiling with host `rustc 1.99.1` and the local registry cache establishes source and Cargo dependency separation on this host, not declared MSRV `1.89` compatibility, hostile toolchain or filesystem isolation, or cross-machine byte reproducibility.

Workspace checks cover both Rust and Python suites across the accepted snapshot:

- **Pre-review Rust and restart checks.** `126` Rust tests passed across all workspace crates (`3` artifact, `2` contract inputs, `30` capture, `12` check library, `2` exitcheck, `23` checking, `3` finding inventory, `5` CLI, `1` offline output, `45` migrate; `.uncede-work/completion-11/rust-tests-final-pre-review.log` `714d4030dba66a2b449ab973fa537bacbad25ad17ec74a61ffd672385802f687`), strict workspace and target Clippy passed (`.uncede-work/completion-11/rust-clippy-final-pre-review.log` `834eb71551322b9e1638e0ffd6a67c1f2e23bdeafb379d344fb0adc1ce9632c2`), `cargo fmt --check` passed, and `3` restart-tool Python tests passed (`.uncede-work/completion-11/restart-tool-tests-final-pre-review.log` `921b60a7fd52e978fbb551cacd29df2d6708879400278e1fcc70fceeb0c6f8e0`). Those runs remain current because the six post-review changes touched Python runner, collector, and benchmark test files only.
- **Post-fix Python and formatting checks.** `120` benchmark Python tests passed after all review fixes (`.uncede-work/completion-11/python-tests-review-fixes-01.log` `d22e21cfb20a5b5e09a1104bcad074235a93934ceff458387bd5b836b41de682`), along with `cargo fmt --check` and `git diff --check`. The Python log retains an existing disclosed unclosed SQLite `ResourceWarning`.
- **No new performance comparison.** `release11` includes no new performance benchmark. Timing data in `compare-final-01` belongs only to historical [verification-release10.md](verification-release10.md).

```sh
cargo fmt --check
cargo test --locked --workspace
cargo clippy --locked --workspace --all-targets -- -D warnings
python3 -m unittest discover -s benchmarks -p 'test_*.py'
python3 -m unittest discover -s tools -p 'test_offline_restart.py'
cargo build --locked --release --workspace
cargo build --locked --release --package uncede-check --examples
python3 -B tools/build_checker.py --out .uncede-work/standalone-build-example
```

## Standalone native fixture verification

The fresh physical `exitcheck` binary checked a retained native Customers and Tasks fixture and its disposable destination copy in `.uncede-work/completion-11/standalone-native-01/result.json` (`c6b93383ad33dff44e72600546c7e9c3625af971e427e31f28b3f8c1c6a29e01`):

- **Evaluation verdict.** Returned `checked` with `required_matched` equal to `22`, `candidate_unchanged` equal to `true`, `probe_tables_restored` equal to `true`, `source_api_access` equal to `false`, and formula results `[14, -14, 0, -4294967296, 4294967294]`.
- **Integrity and CAS closure accounting.** `.uncede-work/completion-11/standalone-native-01/integrity.json` (`2ddc2bf111d8585b00be58df668910aca2890cc7ff1efaa7fd50b1fc16ef2245`) indexes `324` files. That count of `324` already includes the `225`-object (`154,951`-byte, `608`-edge) destination CAS closure recorded in `.uncede-work/completion-11/standalone-native-01/evidence/00062-native-standalone-object-closure.json` (`99af5db7a71b90433f45bc739c527b27ec3c065a9be72f98cd021926e5809a06`); do not add `324` and `225` together.

```sh
exitcheck --store <your-run-dir> \
  --capture <your-run-dir>/capture.ref \
  --candidate <your-run-dir>/candidate.ref \
  --source-trace <trace-digest-or-ref> \
  --probe-copy <your-probe-copy>
```

## Frozen development benchmark

The frozen suite, scorer, and provenance files remained unchanged (`suite.json` `a7837660a230cf9aa9c03a5805fe053c16a154db0dc1f9e8d4729134b831f134`, `score.py` `ea3032348e034fd34193748514ac7e10a23605fbd6b6795bd421c68c72d04790`, `provenance.json` `7c48976e15a5f23156180b696c4e1fcb784a926ecd8bfe7e4f49e0c44af37ac0`). Run summary `.uncede-work/benchmark-runs/completion11-01/summary.json` has SHA-256 `09ef086355b1be95514d620bb68bf7c8f7a055de5a25dc6a1b45c3c101b604a0`.

Independent re-verification via `python3 -B benchmarks/verify.py .uncede-work/benchmark-runs/completion11-01` (`.uncede-work/completion-11/final-execution-01/verify.json` `1ffcb95c3c21078744b7b8ad9ff8add75f9dc93c05a269dc1efe66efdd23d67e`, verification commands `4cc19e4ad119e9037578894ad6c912066d59d2b8ef9ab55471a5bae963dbef8c`, verification result `1ca7d2aae75271f21f394dec861f87258f2c984137aa2af4767d13c0adbf846a`) verified all `8,357` benchmark system index files (`7,786` in `uncede` `157700749285551909166fa692791e7ae80de234d6e7b82a9cb9b6d57ce0cbdb`, `283` in `manual-native` `c34245d82bb5d5d109098b49cfaafcf9080d1c1328e4dd0b2c6ab3206d420d1d`, and `288` in `csv-frozen` `a2aca6c42a44d54d9758a573d635fb31ca5313a5518b1c026bc1558edfffac04`) and confirmed recomputed scores match all retained files.

| System | Protocol cases | Protocol assertions | Evidence class | Native qualified | Scorer exit code | Score SHA-256 | Results SHA-256 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `uncede` | `39 of 39` | `92 of 92` | `hybrid` | `0 of 39` | `0` | `816554910f76b9f2680b2d6d92d1759b185187bd9e02628ed38d0b8adbc07057` | `2c319cf7116ef71705d069d5c54a5170a52d63a8ef98d8d6aa7c6e2a01e6c4df` |
| `manual-native` | `0 of 39` | `9 of 92` | `hybrid` | `0 of 39` | `1` | `a3f3cde204701a0bbaa632974d34967335c8d9f4d29b97e4353d8623ee56f47c` | `e96111bc8f81ed4fc94857af2b1887078a85a3df71d0e82aab25543e698bb74d` |
| `csv-frozen` | `0 of 39` | `4 of 92` | `hybrid` | `0 of 39` | `1` | `a91a6da7fd021565df561dcceef57f33af15be99789bae7de3a599c8521688f1` | `4cc7114fe76d753ce86ef164c70d286d7b25ab1c59a034387510e3e5ea41a64b` |

- **Newly passed protocol cases.** Compared to the historical `release10` score of `27 of 39` cases and `70 of 92` assertions, the remaining `12` cases passed the frozen development protocol in `release11`: `P02`, `P03`, `P04`, `P05`, `G01`, `V02`, `O01`, `A01`, `A02`, `M03`, `M05`, and `M08`.
- **Uncede finding metrics.** Broken behavior detection reached `6 of 6`, positive match recall reached `8 of 8`, truthful unresolved reached `14 of 14`, false preservation on known broken obligations was `0`, unsupported matches on missing evidence was `0`, false changed labels on expected matches was `0`, and unexpected matched labels was `0`.
- **Information asymmetry and baseline reports.** Only `uncede` received the retained native source subset as additional input for its native controls (`retained_native_source_evidence: true`). `manual-native` and `csv-frozen` perform native destination migration steps (`manual-native` reconstructs references and `$Estimate * 2` directly), but neither implements a preservation report. Their report metrics are unavailable, and the unchanged scorer intentionally exits `1` when fewer than all `39` cases pass. Low baseline protocol totals are not measured silent loss or proof of absent native migration behavior.
- **Protocol scope boundary.** All three systems remain `hybrid` with `0 of 39` native-qualified cases. Passing the `39` public development cases does not establish unrestricted Notion equivalence, held-out generalization, or a comparative ranking.

```sh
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

Running `O01` and `O02` additionally requires explicit selection of authorized workspace `4` and passing `--restart-session <your-session> --restart-owner-pid <your-owner-pid>` for `O01`.

## Retained native source subset and operational controls

For its native trace controls (`P02`, `P03`, `P04`, `M03`, `M04`, `M05`), Uncede consumed one retained native capture (`81caa9e097a5eb5d4cad49bd39daac1c8605b3649d216efedb2d1f88d6878f5a`), its frozen contract (`ceebb5714b6e8c73b82ac8523574715fd43b9ca84f1aad964ce50932f4af5bd9`), `34` source CAS objects indexed in `.uncede-work/benchmark-runs/completion11-01/uncede/evidence/02722-native-source-input-index.json` (`84f693e935622385ff5ef6102f1e80bba1f78173e66f5d25ea2ea19a67b95882`), the declared `"South renamed"` contract input, and `3` admitted trace records (`edits`, `reassign`, `rename`) with `0` live Notion or LLM requests.

- **Destination CAS closures and observer counters.** Across the four native pairs, `uncede` retained full reachable destination CAS closures of `225` objects for `healthy` (`P02`, `P03`, `P04`; `154,956` bytes, `608` edges, `cff48a39b9139c9174b65bd24c6cd2748f4c39966a0b99e96b9330fa38304311`), `91` objects for `display-text` (`M03`; `94,766` bytes, `372` edges, `1525c745cd13da9ade0531ef139f8b0dae52a186872331dd9534448a31d1fa56`), `225` objects for `constant-six` (`M04`; `155,441` bytes, `608` edges, `bdc34a8f17dd820a6955b5595e6b3cc5924dc52a83b0a00ff836af1a4f1a395f`), and `225` objects for `plus-three` (`M05`; `155,489` bytes, `608` edges, `f2bcdcf317df5146584d7be20a764c7c9d4349729fb571e6e1d36b2c5a6760d6`). Separate observers recorded `496`, `391`, `498`, and `498` requests against a `2,000`-request per-pair cap (`1,883` total requests, `0` HTTP errors in `.uncede-work/benchmark-runs/completion11-01/uncede/measurements.json` `067c9ffd0932b1353042958b21e6632ccd3c5428a255b5902f21a794c5f2780b`); CLI traffic is outside observer counters. SHA-256 hashes prove CAS integrity and byte identity, not vendor API authentication.
- **Full managed backend restart (`O01`).** Executed last after native, stale, and clean offline restore controls and before baseline runs. All `29` old backend process identities and the prior supervisor exited, the old listener refused connections with `ConnectionRefusedError` (`errno 111`), a new distinct supervisor and listener served `9` equal native observation paths across `34 of 34` assertions (`.uncede-work/benchmark-runs/completion11-01/uncede/evidence/06507-O01-fresh-raw.json` `5604a7dafa05b9fd096027d5e0a164807676aab6da5bc4f89a27bbccac6baf88`). Worker and CLI processes were IP-isolated in a loopback-only network namespace where `1.1.1.1:443` returned `ENETUNREACH` (`errno 101`). The host Grist server and lifecycle controller stayed outside that namespace, and the disposable Grist fixture ran trusted formulas with its Python sandbox disabled, which is not a production sandbox claim.
- **Clean offline restore (`O02`).** Executed with a private tmpfs mount hiding the entire original project checkout and old SQLite journal, keeping `4` withheld paths absent and using `original_journal_used: false` with denied `1.1.1.1:443` egress (`errno 101`). Lifecycle receipt `.uncede-work/benchmark-runs/completion11-01/uncede/evidence/06411-clean-offline-restore-lifecycle.json` (`2147215a58576f2c79f748a7a00c1289479cb924d8362fe1fb603120f5393833`) and egress receipt `.uncede-work/benchmark-runs/completion11-01/uncede/evidence/06413-clean-offline-egress-attempt.json` (`8a80390ce640db92d56fcffc427d23382c2623e7fe2f679d7e039120f6d3dfd4`) retain the exact runtime evidence; fresh native source equivalence remains unverified in offline restore.

## Read-only reviews, runtime cleanup, and remaining limits

Separate read-only Standards (`.uncede-work/completion-11/review/standards-01.md` `5baa1d6c50579a678c59e6d7ce12c4cc2494867c1e353b4d6b3a29b757a845b6`) and Spec (`.uncede-work/completion-11/review/spec-01.md` `ec8cc7300d928ea7635da48f063b30acab3eced6145ad7e79c1130d7e763d370`) reviews each raised two `P2` findings, yielding three distinct fixes in `.uncede-work/completion-11/review/resolution-01.md` (`49e8a016a12baa8585df54d1f84218222db4341225858603ee42c464837f9d7a`) across six Python files:

1. Resolve explicit `--inventory-validator` or packaged `validate_inventory` through `run.inventory_validator` and verify its digest after execution despite `UNCEDE_INVENTORY_VALIDATOR` overrides.
2. Write the complete reachable destination CAS closure through `Evidence.write` into normal `integrity.json` so missing nested objects fail verification.
3. Enforce `BoundedCas` aggregate caps (`2048` distinct objects, `128 MiB`) before opening each distinct object across capture and trace graphs.

An independent closure audit on unchanged retained native evidence in `.uncede-work/completion-11/cas-retention-02/result.json` (`841925b1a2dae0c6123ba13104feed95f17cee8de25c462f59a929557b2da1bb`) indexed `770` files (`766` reachable objects across `225`, `91`, `225`, and `225` closures, `34` distinct source objects, and `0` missing edges) with `service_access: false`. Historical failed proof `01` artifacts and `cas-retention-01` setup attempts remain retained separately and are never counted.

Runtime cleanup by the original lifecycle owner is complete in `.uncede-work/completion-11/cleanup-01/result.json` (`9ba52311e85a6b9eacce105e94c5d913c9d23ac462736c7681ae05a654eb279f`) and `.uncede-work/completion-11/cleanup-01/retention.json` (`87abef10be302c627d599e79d53ba25d911ae257259fda736cc9d42a82dc2b47`). All `8` managed process identities exited, the old listener refused connections (`errno 111`), the managed Grist route was removed with zero retained application servers (no fixture server URL remains running), the shared TLS proxy remained live, and persistent native state plus all `8,681` indexed main and standalone files (`7,786 + 283 + 288 + 324`) and final artifact digests stayed intact.

Remaining limits match [verification-release11.json](verification-release11.json):

- Only the bounded `prop("...") * 2` integer-doubling family with signed 32-bit inputs is translated as an active formula. Null or out-of-domain operands block unless explicitly materialized and keep edit-trace obligations unresolved.
- Workspace sharing, rich page bodies, and multi-target relation translation remain out of scope.
- Capture is non-atomic; missing observations and drift remain unresolved.
- Creation recovery requires exclusive destination control.
- `release11` is a fixed hybrid development benchmark (`0 of 39` native-qualified), not unrestricted native equivalence, held-out testing, performance comparison, or comparative ranking.
- Standalone `exitcheck` compilation on `rustc 1.99.1` leaves declared MSRV `1.89`, hostile isolation, and cross-machine byte reproducibility unverified.
