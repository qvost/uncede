# Standalone checker build

`build_checker.py` copies only the current `crates/artifact` and `crates/check` sources into a fresh workspace. Their crate files remain byte-identical. It derives a minimal root manifest from the current shared dependency and package settings, including the declared Rust `1.89` minimum, and selects the exact transitive package entries from the current root `Cargo.lock`.

```sh
python3 -B tools/build_checker.py --out .uncede-work/independent-build-v2
```

The output must be new. Use another fresh path after source changes. The tool refuses to overwrite an earlier run. Historical `.uncede-work/independent-build` evidence remains untouched.

The release command is `cargo build --locked --release --package uncede-check --bin exitcheck`, with an explicit manifest path and `CARGO_BUILD_JOBS=4`. The build uses a separate compiled target. A private Cargo home excludes user Cargo configuration and may reuse the normal registry cache. Cargo runs from `/` to avoid checkout ancestor configuration. Normal Cargo registry downloads are allowed. Source symlinks, unexpected local dependencies, nonstandard locked sources, and source snapshots over 200 files or 16 MiB are rejected.

`input-files.json` retains the SHA-256 inventory of the exact source inputs, root manifest, and root lock. The generated minimal manifest and selected lock are retained under `workspace`. `commands.json` and command logs retain the actual build, compiler versions, `cargo tree`, full Cargo metadata, and standalone help invocation. `result.json` records the executable hash and location. Verification requires that only `uncede-artifact` and `uncede-check` appear as local packages, no capture/migration/CLI package enters the graph, and the lock and copied inputs remain unchanged.

This proves physical source separation, Cargo dependency separation, and a successful build with the recorded host compiler. It does not establish a hermetic compiler sandbox, native product behavior, compilation on Rust 1.89, or identical executable bytes across machines. Application credentials are not inherited by the build commands. Native execution of the resulting `exitcheck` remains a separate verification step.
