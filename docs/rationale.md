# Architecture rationale

## Problem

An export can omit information. A destination can lack a behavior even when the source describes it completely. A converter can also introduce its own defect. These cases need different findings, and none can be diagnosed reliably by checking the converter's own normalized representation. The first system must remain small enough to deliver one useful migration path.

## Usage

The caller captures selected Notion databases, assesses the capture, then requests migration into a new isolated Grist document. The migration operation invokes the checker and returns findings automatically. An independent evaluator can rerun `exitcheck` without importing the migration implementation. See the [usage and interfaces](type-sketch.md).

## Shape

Use three deep modules. Capture hides source traversal, pagination, provenance, and observation gaps. Migration hides direct Notion-to-Grist translation, identity allocation, formula lowering, staged writes, and recovery. Checking hides contract admission, independent observations, comparison, and evidence grading. A shared artifact format contains data definitions and byte-level validation, without shared semantic evaluation.

The module interfaces expose substantial behavior through a small set of complete operations. Callers do not coordinate parsers, relation patching, journal updates, and report counters. Each invariant has one owner, and external wire formats remain private, following codebase-design's depth and locality principles and architect's boundary-discipline guidance.

## Synthesis decision

Two independent candidates were read in full. Candidate A centered a bounded intermediate workspace representation. Candidate B centered a direct pair-specific migration program and an evidence sidecar. B is the base because one source and one destination do not yet establish a reusable semantic seam. Retain A's dedicated capture ownership, immutable capture extension, and dependency invalidation.

Both candidates agreed on checker independence, explicit uncertainty, and recoverable staging. A separate audit identified native edit access, inherited sharing, and overstated impossibility claims as constraints. Only one model family was available, so both candidates used that family and the lead performed synthesis. A judge from another model family was unavailable. This was independent design exploration, not multi-model agreement.

## Tradeoffs accepted

- Accept pair-specific translation in exchange for keeping vendor semantics local. Multiple routes may eventually justify extracting a verified common fragment.
- Accept independent semantic decoding in exchange for catching shared-converter mistakes. Common-mode interpretation errors remain possible.
- Accept a narrow formula family and incomplete sharing reconstruction in exchange for an inspectable first result.
- Accept immutable captures and reruns in exchange for reproducible findings and explicit staleness.

## Alternatives considered

A public universal workspace representation would expose concepts whose meaning is not yet established across products. A single normalized interpreter for conversion and checking would hide differences from both. A hosted agent coordinating every user migration would introduce an inference dependency where reviewed rules suffice.

## Open questions and risks

Can controlled Notion fixtures supply native edit evidence for the proposed formula and relation cases? Can the chosen Grist deployment establish an isolated destination without inherited sharing? Can a native loss witness satisfy its full observation model? The last question affects the research claim, while the first two affect the initial migration scope.

## Next implementation step

Build the duplicate-customer relation migration and independent identity checker against one complete controlled capture, then add one live formula and source-native edit traces.
