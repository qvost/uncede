# Usage and type sketch

All declarations are proposed Rust-like sketches with unimplemented bodies. They are not a compiling crate or a claim that the integrations work. The artifact format is versioned independently of the Rust declarations. Runtime handles have private constructors; persisted input must be decoded and validated before use.

## Caller's usage

An ordinary migration caller supplies selected source identities, a behavior contract, and runtime connections. The migration module handles planning, journal ownership, writes, and the checker invocation.

```rust
let capture = captures.capture(CaptureRequest {
    input: CaptureInput::NotionReads {
        scope_file: "scope.json".into(),
        connection: work_connection,
    },
    output: "captures/team".into(),
}).await?;

let assessment = migration.assess(AssessRequest {
    capture: capture.reference(),
    contract_file: "customers-tasks.json".into(),
    output: "runs/team".into(),
})?;

let plan = match assessment.staging {
    Staging::Ready(plan) => plan,
    Staging::Blocked(reasons) => return show_blockers(reasons),
};

let result = migration.migrate(MigrateRequest {
    plan,
    destination: local_grist_connection,
    probes: None,
}).await?;

match result {
    MigrationOutcome::Checked { candidate, evaluation } => show_report(evaluation, candidate),
    MigrationOutcome::Partial { candidate, evaluation } => show_report(evaluation, candidate),
    MigrationOutcome::Blocked { reasons } => show_blockers(reasons),
    MigrationOutcome::Interrupted { run, recovery } => show_recovery(run, recovery),
}
```

An independent evaluator receives original evidence, the frozen contract, and the actual candidate. It cannot receive an expected-results object from the migration module.

```rust
let evaluation = checker.evaluate(EvaluateRequest {
    capture: saved_capture,
    contract: frozen_contract,
    candidate: candidate_reference,
    destination: read_connection,
    native_traces: admitted_native_evidence,
    probes: None,
}).await?;
```

A research worker proposes a case and submits it for separate admission. The worker cannot mint a trusted finding, expected answer, or native witness by constructing a serialized object with the right tag.

```text
propose workspace and hypothesis
  -> execute permitted controlled experiment
  -> preserve native observations and minimize case
  -> independent contract/evidence review
  -> admit versioned case
  -> evaluate held-out candidate with the released checker
```

## Shared artifact data

The following declarations illustrate meaning and ownership. Private fields and constructors are intentional. Reopening an artifact verifies schema, digest, dependencies, and applicable semantic checks. A type or hash does not authenticate a vendor response.

```rust
struct Digest([u8; 32]);
struct CaptureRef { digest: Digest }
struct ContractRef { digest: Digest }
struct PlanRef { digest: Digest }
struct CandidateRef { digest: Digest }
struct EvaluationRef { digest: Digest }
struct CaseRef { digest: Digest }
struct ObligationId(String);
struct SourceInstanceId(String);
struct SourceObjectId(String);
struct SourcePropertyId(String);
struct NonEmpty<T> { first: T, rest: Vec<T> }

struct ObjectIdentity {
    instance: SourceInstanceId,
    object: SourceObjectId,
}

struct ObservationRef {
    blob: Digest,
    pointer: String,
}

struct Supported<T> {
    value: T,
    observations: NonEmpty<ObservationRef>,
}

enum Knowledge<T> {
    Observed(Supported<T>),
    ObservedAbsent { evidence: NonEmpty<ObservationRef> },
    Unobserved { cause: ObservationGap },
    Conflicted { first: Supported<T>, other: NonEmpty<Supported<T>> },
}

enum ObservationGap {
    NotInChannel,
    NotAttempted,
    IncompleteEnumeration,
    VisibilityUnestablished,
    ReadFailed { evidence: NonEmpty<ObservationRef> },
    InconsistentInterval,
}

enum RelationCoverage {
    EnumerationExhausted { receipts: NonEmpty<ObservationRef> },
    Partial { receipts: NonEmpty<ObservationRef> },
    Unknown,
}

struct RelationObservation {
    targets: Knowledge<Vec<ObjectIdentity>>,
    enumeration: RelationCoverage,
    visibility: VisibilityAssessment,
}
```

`VisibilityAssessment` is a separately validated record of what access was observed and what the capture assumes. Enumeration exhaustion alone cannot construct a complete-relation claim. `ObservedAbsent` requires evidence of absence in the bounded inventory. It cannot be constructed from an ambiguous 404. `Knowledge<Option<T>>` distinguishes an observed null from absence or a missing observation.

These are shared data shapes. The migration and checking modules each derive their interpretations from original source observations independently. There is no shared `normalize_relation()` or formula evaluator in the artifact crate.

## Capture module

```rust
enum CaptureInput {
    ExportArchive { path: PathBuf },
    NotionReads { scope_file: PathBuf, connection: RuntimeConnection },
}

struct CaptureRequest { input: CaptureInput, output: PathBuf }

struct ExtendRequest {
    parent: CaptureRef,
    reads: NonEmpty<PermittedRead>,
    connection: RuntimeConnection,
    output: PathBuf,
}

struct CaptureManifest {
    format_version: u32,
    channel: ObservationChannel,
    scope: DeclaredSourceScope,
    interval: ObservationInterval,
    consistency: ConsistencyAssessment,
    observations: Vec<ObservationRef>,
    parent: Option<CaptureRef>,
}

impl CaptureModule {
    async fn capture(&self, request: CaptureRequest) -> Result<Capture, CaptureError> {
        todo!("collect permitted observations, record gaps, seal immutable root")
    }

    async fn extend(&self, request: ExtendRequest) -> Result<Capture, CaptureError> {
        todo!("retain parent evidence and produce a distinct child capture")
    }
}
```

The connection contains a runtime-only credential handle. It is not serializable. Observation-channel metadata records authority, scope, interface version, and allowed follow-up procedures without recording credentials. Capture errors can yield an explicitly incomplete capture when useful; they cannot yield a fabricated complete capture.

## Behavior contract and findings

```rust
enum Query {
    ReadField { object: ObjectIdentity, property: SourcePropertyId },
    ReadReference { object: ObjectIdentity, property: SourcePropertyId },
}

enum Edit {
    SetField { object: ObjectIdentity, property: SourcePropertyId, value: Scalar },
    SetReference {
        object: ObjectIdentity,
        property: SourcePropertyId,
        target: ObjectIdentity,
    },
}

enum Scenario {
    Snapshot { query: Query },
    EditTrace { steps: NonEmpty<TraceStep> },
    Capability { feature: DeclaredFeature },
}

enum TraceStep { Query(Query), Edit(Edit) }

struct Obligation {
    id: ObligationId,
    scenario: Scenario,
    admissible_domain: DomainRef,
    comparison: ComparisonRef,
    evidence_requirement: EvidenceRequirement,
    required: bool,
}

enum Disposition {
    Native,
    Materialized { retained_value: ObservationRef },
    Archived { retained_content: Digest },
    Omitted { reason: String },
}

enum MatchEvidence {
    CapturedReads { source: NonEmpty<ObservationRef>, destination: NonEmpty<ObservationRef> },
    NativeTrace { case: CaseRef, scope: TraceApplicability, receipts: NonEmpty<ObservationRef> },
}

enum Finding {
    Matched { obligation: ObligationId, evidence: MatchEvidence },
    Changed { obligation: ObligationId, counterexample: CounterexampleRef },
    Unresolved { obligation: ObligationId, cause: CheckingGap },
}

struct Evaluation {
    capture: CaptureRef,
    contract: ContractRef,
    candidate: CandidateRef,
    checked_state: DestinationStateRef,
    checker_build: Digest,
    findings: Vec<Finding>,
    dispositions: Vec<ObligationDisposition>,
    coverage: Coverage,
}
```

The checker produces exactly one primary finding for every frozen obligation. Invalid submitted finding sets with duplicates, omitted obligations, or unknown IDs are rejected. Evidence weaker than the requirement cannot support `Matched`; it produces `Unresolved` rather than preventing an evaluation. Coverage is derived from the fixed obligations and findings. Native trace applicability states the actual tested case and assumptions. It cannot relabel a finite fixture result as exhaustive customer-workspace verification.

`Scalar` is a closed union of supported typed values. The formula parser and evaluator are private to migration. The contract's query/edit language is bounded behavior vocabulary, not a universal workspace representation. Capability gaps, observation gaps, and operational gaps have different `CheckingGap` variants.

The first formula contract admits only `Estimate * 2`, with integer `Estimate` in the inclusive interval `[-2147483648, 2147483647]`. Capture validates the current operand and contracts validate trace edits. Out-of-domain values may still satisfy a snapshot obligation, but cannot inherit this fragment's recalculation evidence. Native fixtures must confirm the fragment. Schema/property-rename edits are outside the first edit language.

## Migration module

```rust
struct AssessRequest {
    capture: CaptureRef,
    contract_file: PathBuf,
    output: PathBuf,
}

enum Staging {
    Ready(PlanRef),
    Blocked(NonEmpty<AssessmentBlocker>),
}

struct Assessment {
    staging: Staging,
    contract: ContractRef,
    forecasts: Vec<PlannedDisposition>,
}

struct PlanCommitment {
    capture: CaptureRef,
    contract: ContractRef,
    compiler_build: Digest,
    rule_set: Digest,
    destination_profile: Digest,
    decisions: Digest,
    private_target_program: Digest,
}

struct MigrateRequest {
    plan: PlanRef,
    destination: RuntimeConnection,
    probes: Option<DisposableProbeSession>,
}

struct CandidateManifest {
    plan: PlanRef,
    document: GristDocumentIdentity,
    identity_correspondence_claim: Digest,
    observed_state: DestinationStateRef,
}

enum MigrationOutcome {
    Checked { candidate: CandidateRef, evaluation: EvaluationRef },
    Partial { candidate: CandidateRef, evaluation: EvaluationRef },
    Blocked { reasons: NonEmpty<MigrationBlocker> },
    Interrupted { run: RunRef, recovery: RecoveryState },
}

impl MigrationModule {
    fn assess(&self, request: AssessRequest) -> Result<Assessment, AssessError> {
        todo!("freeze obligations through checking, interpret source, compile direct plan")
    }

    async fn migrate(&self, request: MigrateRequest) -> Result<MigrationOutcome, MigrationError> {
        todo!("validate commitments, reconcile run, write isolated candidate, invoke checker")
    }
}
```

The private target program contains concrete Grist table/column definitions, row allocations, reference patches, and reviewed formula templates. It is not a published universal representation. The run journal owns effect intents, receipts, identity mapping, and reconciliation states. The immutable candidate manifest publishes the proposed correspondence without exposing the journal schema to checking. The checker independently validates that claim.

A `Checked` constructor is private. It requires `Matched` for every required obligation, admitted applicable evidence meeting each requirement, and the destination-access requirement for the evaluated state. A required `Changed` or `Unresolved` produces `Partial`. Optional gaps remain in the report. A transport interruption without an evaluation produces `Interrupted`.

Assessment forecasts never use the checked finding types. Unknown outcomes remain unknown until evaluation. A failed transport or checker call cannot manufacture a `Checked` result. Local journal locking permits one writer per run, while remote conflicts still require detection.

## Checking module

```rust
struct FreezeRequest {
    capture: CaptureRef,
    requested_contract: PathBuf,
}

struct EvaluateRequest {
    capture: CaptureRef,
    contract: ContractRef,
    candidate: CandidateRef,
    destination: RuntimeConnection,
    native_traces: Vec<CaseRef>,
    probes: Option<DisposableProbeSession>,
}

struct DisposableProbeSession {
    source_fixture: VerifiedSourceFixture,
    destination_fixture: VerifiedDestinationFixture,
    source_write: ScratchSourceConnection,
    destination_write: ScratchDestinationConnection,
}

impl CheckingModule {
    fn freeze(&self, request: FreezeRequest) -> Result<ContractRef, ContractError> {
        todo!("validate admitted comparison rules and reconcile observed feature inventory")
    }

    async fn evaluate(&self, request: EvaluateRequest) -> Result<Evaluation, CheckingError> {
        todo!("independently observe, compare frozen obligations, derive findings and coverage")
    }
}
```

Regular checking has read authority to the candidate. It can consume already recorded native evidence. New edit probes require an explicit optional `DisposableProbeSession` carrying separately scoped source and destination write authority. Checking validates the fixture identities, their initial states, and the destination copy's correspondence to the candidate when opening the session. Its private constructor must not accept a production source as a scratch fixture. A serialized case reference never grants write authority.

Migration forwards an explicitly supplied session to checking. With `probes: None`, neither operation creates source edit authority implicitly. Missing applicable native traces leave the relevant obligations `Unresolved`. A candidate's disposable destination copy can be edited without editing the user's candidate; correspondence and observation-state bindings must still be checked.

## Loss-witness artifacts

```rust
struct WitnessClaim {
    channel: ObservationChannelRef,
    first_source_state: SourceStateRef,
    second_source_state: SourceStateRef,
    differing_query: QueryRef,
}

enum WitnessSubmission {
    Modeled { claim: WitnessClaim, executable_model: Digest },
    Native { claim: WitnessClaim, native_binding: NativeBindingEvidence },
}

enum CheckedWitness {
    Model { model: Digest, claim: Digest, checker: Digest },
    Native { channel: ObservationChannelRef, claim: Digest, binding: Digest },
}
```

Witness checking is a separate research operation. It validates state feasibility, the complete declared observation procedure, equality of its outputs, and inequality of the declared query. Native checking must additionally validate the supplied native binding and state its trust assumptions. Deterministic equality does not cover an undeclared randomized or adaptive channel.

A model witness never constructs a native unavailability finding. A native witness can support a report about non-reconstructibility only when its channel, possible states, query, and capture context match that report's claim. Otherwise the report retains an unresolved observation gap.

## Storage shape

```text
runs/team/
  capture.ref                Immutable input root
  contract.ref               Frozen inventory and comparisons
  plan.json                  Plan commitment and dispositions
  run.sqlite                 Mutable, one journal writer
  objects/<digest>           Immutable observations and other artifacts
  evaluations/<digest>.json Immutable findings for a checked state
  report.json                Derived pointer to a particular evaluation
  report.html                Derived human-readable findings
```

Root references bind immutable artifacts. Journal recovery must validate them before writing. Reports are regenerable and never authoritative state. Content hashes, schema versions, and opaque handles prevent several classes of accidental misuse; they do not replace native evidence, authorization checks, or independent comparison.
