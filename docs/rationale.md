# Architecture proposal rationale

This document records the rationale for the original 2026-12-05 architecture proposal. Its usage and interfaces describe the proposed design. Use the [README](../README.md) for the implemented CLI and the [documentation index](README.md) for later verification records.

## Problem

An export can omit information. A destination can lack a behavior even when the source describes it completely. A converter can also introduce its own defect. These cases need different findings, and none can be diagnosed reliably by checking the converter's own normalized representation. The first system must remain small enough to deliver one useful migration path.

## Usage

The caller captures selected Notion databases, assesses the capture, then requests migration into a new isolated Grist document. The migration operation invokes the checker and returns findings automatically. An independent evaluator can rerun `exitcheck` without importing the migration implementation. See the [usage and interfaces](type-sketch.md).

## Module boundaries

Capture owns source traversal, pagination, provenance, and observation gaps. Migration owns direct Notion-to-Grist translation, identity allocation, formula lowering, staged writes, and recovery. Checking owns contract admission, independent observations, comparison, and evidence grading. The shared artifact format contains data definitions and byte-level validation without semantic evaluation.

Each module exposes complete operations. Callers do not coordinate parsers, relation patching, journal updates, or report counters. Each invariant has one owner, and wire formats remain private.

## Selected design

The review compared a bounded intermediate workspace representation with a direct pair-specific migration program and separate evidence. It selected the direct route because one source and one destination do not establish which semantics can be shared. The selected design retained dedicated capture ownership, immutable capture extension, and dependency invalidation from the other proposal.

Both proposals kept checking independent, reported uncertainty, and included write recovery. A separate audit identified native edit access, inherited sharing, and limits on information-loss claims as constraints. The [review record](review-evidence.md) describes the review process and its limits.

## Tradeoffs accepted

- Pair-specific translation keeps vendor semantics local. Multiple implemented routes may later justify a verified common representation.
- Independent semantic decoding can catch converter mistakes. Both implementations can still make the same interpretation error.
- A narrow formula family and incomplete sharing reconstruction keep the first implementation small enough to inspect.
- Immutable captures and reruns make findings reproducible and staleness explicit.

## Alternatives considered

A universal workspace representation would expose concepts whose meaning has not been established across products. A shared normalized interpreter could let the same mistake pass through conversion and checking. A hosted agent for each migration would add an inference dependency to work that fixed rules can perform.

## Open questions at the proposal review

Can controlled Notion fixtures supply native edit evidence for the proposed formula and relation cases? Can the chosen Grist deployment establish an isolated destination without inherited sharing? Can a native loss witness satisfy its full observation model? The last question affects the research claim, while the first two affect the initial migration scope.

## Proposed first implementation step

Build the duplicate-customer relation migration and independent identity checker against one complete controlled capture, then add one live formula and source-native edit traces.
