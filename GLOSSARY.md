# Workspace exit

This context describes leaving a cloud workspace while retaining declared behavior and identifying what the available evidence cannot establish.

## Language

**Workspace**:
A bounded collection of related records, content, and behavior selected for migration. It is not automatically the user's entire vendor account.

**Object identity**:
A source object identifier together with its source instance. A display name is not an object identity.

**Observation channel**:
The explicitly allowed procedure through which a migration obtains information, including its scope, principal, and permitted follow-up reads.

**Observation**:
A recorded response or artifact produced by an observation channel.

**Capture**:
An immutable collection of observations with a declared scope, observation times, and known visibility or consistency limits.

**Evidence bundle**:
The observations and supporting records used to inspect or reproduce a preservation claim.

**Behavior contract**:
A fixed inventory of behavior to assess, including admissible inputs, edits, comparisons, and the evidence each claim requires.

**Obligation**:
One behavior claim in a behavior contract. An obligation can remain unresolved or unsupported.

**Migration plan**:
A proposed reconstruction tied to a particular capture, behavior contract, translation rules, and destination profile.

**Candidate**:
The actual destination document produced by an attempted migration.

**Evaluation**:
The recorded checking of a candidate against a behavior contract and its evidence requirements.

**Finding**:
An evaluation's result for one obligation, with its scope, supporting observations, and limitations.

**Materialized**:
A retained value that does not retain the calculation or other behavior that produced it.

**Archived**:
Retained content whose original interaction is not provided by the destination.

**Unresolved**:
A claim for which the available evidence does not justify a result.
_Avoid_: Failed, absent, lost, impossible, when the evidence only establishes uncertainty.

**Loss witness**:
Two feasible source states that produce the same observations through a declared channel but different answers to a declared query. A witness applies only to its stated channel and source model.

**Distinguishing read**:
An authorized observation that separates states left ambiguous by an existing observation channel.

**Native trace**:
A recorded query and edit sequence executed by the actual source or destination product. A simulated sequence is not a native trace.
