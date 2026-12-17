# Documentation

Start with the root [README](../README.md) for build instructions and CLI examples. The [glossary](../GLOSSARY.md) defines the evidence and migration terms.

## Architecture

The original design documents describe the proposal reviewed on 2026-12-05. Their interfaces and file layouts are sketches, not the current API reference.

- [Architecture proposal](architecture.md)
- [Proposal rationale](rationale.md)
- [Usage and type sketch](type-sketch.md)
- [Proposal review record](review-evidence.md)
- [Independent checking decision](adr/0001-independent-checking.md)
- [Direct first-route decision](adr/0002-direct-first-route.md)

The crate references describe the implemented [migration operations](../crates/migrate/README.md) and [independent checker](../crates/check/README.md).

## Operation guides

The guides stay beside the scripts in `tools/`. Native workflows require the authorized disposable resources named in each guide.

- [Build the standalone checker](../tools/README-checker.md)
- [Run native Grist integration](../tools/README-native.md)
- [Create and probe a disposable Notion fixture](../tools/README-notion.md)
- [Run source trace controls](../tools/README-source-controls.md)
- [Verify restoration with CLI network denial](../tools/README-offline.md)
- [Measure route and build performance](../tools/README-perf.md)
- [Run background migration jobs](../crates/cli/README.md)

## Benchmarks

- [10,000-task migration batching results](benchmarks/migration-batching.md)
- [Development benchmark guide](../benchmarks/README.md)
- [Frozen v0 benchmark contract](../benchmarks/CONTRACT.md)
- [v1 RefList benchmark contract](../benchmarks/v1/contract-v1.md)

Contracts define evaluation requirements. A contract does not establish completed work or measured results.

Full v1 campaigns require separately supplied reviewed freeze, decisions, clarifications, and authorized source evidence. The generic tools and synthetic tests are included. Historical native campaign inputs and receipts remain local.

## Verification records

Each record applies to its named release and source snapshot. Later source changes need separate verification. The local release12 binary bundle stays under `.uncede-work/releases/` and is not distributed with the repository.

| Release | Human-readable record | Machine-readable record |
| --- | --- | --- |
| v0.1.0 | [Verification](verification-v0.1.0.md) | [Release assets](https://github.com/qvost/uncede/releases/tag/v0.1.0) |
| local release12 | [Verification](verification-release12.md) | [JSON](verification-release12.json) |
| release11 | [Verification](verification-release11.md) | [JSON](verification-release11.json) |
| release10 | [Verification](verification-release10.md) | [JSON](verification-release10.json) |
| release09 | [Verification](verification.md) | Not included |

The records retain exact claims, digests, commands, and limits. They include local evidence paths under `.uncede-work/`. Raw native captures, private receipts, runtime state, credentials, and compiled binaries are not distributed with the repository. Those paths will not resolve in a clean clone. The December 5 HTML review report and screenshots are also not distributed.

Use your own authorized disposable source and destination scopes and fresh output directories to reproduce a run. A digest establishes byte identity. It does not authenticate the source service or substitute for the unavailable raw evidence.
