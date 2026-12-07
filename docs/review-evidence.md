# Architecture review evidence

Prepared on 2026-12-05. This note records the architecture work and evidence available on that date. The subsequent implementation is described in the [README](../README.md) and [verification status](verification.md).

## Design review

Two independent design agents produced a bounded intermediate-workspace architecture and a direct pair-specific architecture. Both candidates were read end to end. The direct route was selected for locality and smaller speculative semantics. Capture ownership and immutable evidence extension were retained from the other candidate. A separate audit reviewed the brief and the resulting package. Only one model family was available; no review from another model family occurred.

The package review found and corrected inconsistent handling of blocked/interrupted outcomes, an implicit edit-probe authority path, and an imprecise checked-result predicate. It also pinned the first formula domain and narrowed the property-rename claim. A focused follow-up review confirmed those corrections. This is document review, not verification of native behavior.

The workflow from improve-codebase-architecture was adapted to a greenfield design. There was no exit-compiler codebase, glossary, ADR, or commit history to refactor. Before diagrams show hypothetical failure-prone designs and are labeled accordingly. Proposed modules and runtime paths are not represented as existing code.

## Primary-source inspection

The first-route decision used current original Notion schema/value documentation and Grist reference, formula-column, document-copy, and history documentation. Context7 lookup preceded named-product documentation browsing. Sources supporting route feasibility are linked next to the relevant claims in [architecture.md](architecture.md). This was documentation inspection; no account was connected and no competing importer was run.

BLANK returned no matching installable report or migration module and reported unavailable reranking. Inspected references included Effective HTML's diagram explanation and live artifact, Oxide's RFD explanation, Glyph's original integration examples, and Meng To's technical-layout source. Effective HTML's guidance supported a focused ownership diagram and separate comparison views. The typography engine and 3D technical treatment did not fit this static explanation and were not used. No registry package was installed. GitHub's directory endpoint returned 403; original raw files were accessible.

## Report delivery and rendering

The [HTML report](/tmp/architecture-review-20261205T142952246059.html) was opened with the desktop's file handler and inspected through Agent Browser at 1440 × 1100, 900 × 1000, and 390 × 844. The Mermaid diagram rendered. The page had no horizontal overflow at those sizes. The document link opened the actual type sketch. Keyboard focus had a visible 3-pixel outline. No browser page errors were reported. Computed checks found no visible borders; a default Mermaid tooltip border was removed.

Visual inspection found a Tailwind reset overriding heading sizes and an overbroad rule breaking inline code into blocks. Both were corrected and the output was inspected again. The report uses CDN-hosted Tailwind and Mermaid, so those assets require network access when the file opens. The static prose and custom diagrams are contained in the HTML file.

Retained evidence includes the [desktop view](/tmp/arena-exit-compiler-20261205/architecture-desktop.png), [mobile view](/tmp/arena-exit-compiler-20261205/architecture-mobile.png), [desktop claim view](/tmp/arena-exit-compiler-20261205/architecture-claims.png), and [mobile claim view](/tmp/arena-exit-compiler-20261205/architecture-mobile-claims.png). Temporary evidence paths last only while the host retains them. Browser sessions created for inspection were closed. No development server was started.

## Work unverified at the architecture review

No compiler code, tests, builds, migration experiments, source-native edit traces, loss-witness experiments, crash-recovery experiments, or performance measurements ran during the December 5 architecture task. The declarations are explicitly non-compiling sketches. The architecture, formula compatibility, destination access assumptions, and research yield require implementation and independent execution. No commit, push, external publication, or external message was made.
