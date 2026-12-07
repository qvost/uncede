# Native source adversarial controls

`native_source_controls.py` checks the declared Customers/Tasks behavior against original native Notion evidence. It restores six new native Grist documents into explicitly selected disposable workspace `4`. Each control has its own candidate and an identical disposable probe copy.

The script never contacts Notion. It reads the supplied source run and portable backup locally. It discovers `source_trace` references in the run, or accepts repeated `--source-trace` digest or reference arguments. It checks content hashes and frozen sequence bindings, then copies only each selected trace object and its response-body closure into each restored store. The product backup and its evidence closure remain unchanged. Original journals are not copied.

Run local checks before account execution:

```sh
python3 tools/native_source_controls.py --self-check
python3 tools/native_source_controls.py --source-run .uncede-work/native-notion/account-01/run-01 --backup .uncede-work/native-notion/account-01/backup-01 --inspect-inputs
```

These commands do not read runtime credentials or make network requests. Input inspection verifies integrity and sequence bindings. The independent checker still decides whether the retained source traces are admitted evidence.

For native execution, build the exact CLI and independently buildable checker. Supply `GRIST_URL` and `GRIST_API_KEY` through the runtime environment, then run:

```sh
python3 tools/native_source_controls.py --source-run .uncede-work/native-notion/account-01/run-01 --backup .uncede-work/native-notion/account-01/backup-01 --workspace 4 --cli target/release/uncede --checker target/release/exitcheck --out .uncede-work/native-notion/account-01/source-controls-01
```

The output directory must be new and must not overlap either input. The harness records executable hashes and checks them before and after every command. Credentials stay in runtime environments and authorization headers. They are never command arguments or saved environment dumps. Source and LLM credential variables are removed from child processes. This is not a network-denial proof.

The controls are:

- Healthy. Both executables must match every required declared obligation, including native edit sequences.
- Wrong reference. Both restored documents receive a conditional reference change between two distinct customer identities with exactly equal observed names. Only that reference may change. The exact reference snapshot finding must become `changed`.
- Frozen formula output. Both restored documents replace the live Numeric formula with a safe numeric constant read from its actual initial result. Every native row snapshot must remain equal. The native Numeric formula metadata finding must still match, while the original admitted source edit sequence must become `changed`. The harness computes no formula answers.

For every case, both the Uncede CLI and standalone `exitcheck` consume the original trace objects and an explicit owned probe copy. Their finding statuses must agree. The harness observes stable native history, effective owner-only access, data and schema before mutations. Reference changes use native conditional predicates over the actual prior row. Every mutation must bind one native action and its receipt hash. Checking must preserve candidate history and restore the probe's initial data and schema.

Healthy edit findings must retain executed destination probe receipts bound to the original source trace digests. The frozen-output finding must retain a native counterexample with the declared query count and successful restoration. A changed tag without that execution evidence does not satisfy this control.

The script reads and writes only its fresh restored documents. It closes those documents through native `force-reload` on completion and retains them for inspection. It never deletes documents. Failed closure is reported as a failed run. A lost restore response can leave an ambiguous new document, which is reported rather than followed by another blind import.

The control input is bounded to `8` mapped tables, `1000` mapped/native rows, `32` traces, `128` steps per trace, `32` capture ancestors, `2048` source evidence objects and `256 MiB` of source evidence. Individual files and HTTP bodies are limited to `64 MiB`. This targets the small native first-route fixture. A formula column with differing initial row results is rejected because replacing it with one constant would change the initial snapshot.

Receipts retain actual CLI stdout/stderr, native request bodies and response hashes, exact input digests, copied trace closure digests, independent checker CAS results and control assertions. Native source provenance still depends on the collectors and their admission rules. Passing these controls establishes the executed scope only. It establishes no benchmark ranking or general formula compatibility.
