---
status: proposed
---

# Check original evidence and actual destination behavior independently

The checking module must not import the migration module, its formula evaluator, its source decoder, or its semantic normalization. It may share artifact schemas, identifiers, and byte-level integrity checks. Expected results come from admitted contracts, original observations, and native product traces. This deliberately duplicates some interpretation work because a shared semantic mistake could otherwise make a broken migration pass. Independence reduces that risk and does not eliminate common mistakes in the contracts or capture implementation.
