# Synthetic Notion capture fixtures

These twelve inputs are independently authored API-shaped synthetic observations. They are not exports from a native Notion workspace and cannot verify native API compatibility or source behavior.

Each fixture includes a version 0 manifest, its SHA-256 digest, and content-addressed JSON response bodies. `uncede_capture::import_fixture` verifies those hashes, redacts continuation metadata, and reseals the observations with `EvidenceOrigin::Synthetic` in artifact format version 1.

The cases cover Customers/Tasks, explicit property projection, incomplete queries, inaccessible relations, unsupported formulas, schema drift, null operands, retry receipts, encoded property IDs, unknown fields, one-way relations with multiple targets, and formula domain boundaries.

The source research and generator were retained separately in `.uncede-work/preflight/notion`. Fixture names and payloads do not claim an observed native result. Tests must keep synthetic and native origins distinct.
