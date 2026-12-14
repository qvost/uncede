import { useState } from 'react'

// Counts come directly from Table 2. A square represents one finding, in aggregate.
const cases = [
  {
    name: 'Healthy reconstruction',
    matched: 22,
    changed: 0,
    unresolved: 2,
    verdict: 'Checked',
    detail: 'All 22 required checks matched. The two unresolved checks were optional.',
  },
  {
    name: 'Wrong reference target',
    matched: 17,
    changed: 2,
    unresolved: 5,
    verdict: 'Partial',
    detail:
      'The reference pointed to the wrong record. Some edits depended on that link, so the checker could not evaluate them.',
  },
  {
    name: 'Constant native formula',
    matched: 21,
    changed: 1,
    unresolved: 2,
    verdict: 'Partial',
    detail:
      'The formula returned 6 for every input. It passed the initial comparison and failed the edit check.',
  },
  {
    name: 'Input plus three formula',
    matched: 21,
    changed: 1,
    unresolved: 2,
    verdict: 'Partial',
    detail:
      'Adding 3 and doubling both turn 3 into 6. After the edit to 7, adding 3 gives 10 and doubling gives 14.',
  },
  {
    name: 'Display-text reference',
    matched: 17,
    changed: 4,
    unresolved: 3,
    verdict: 'Partial',
    detail:
      'The displayed name survived as text. A name alone cannot identify the linked record. This test allowed no edit probes.',
  },
] as const

export function ControlFigure() {
  const [selected, select] = useState(2)
  const result = cases[selected]
  return (
    <div className="control-figure">
      <h4>How did each reconstruction perform?</h4>
      <div className="comparison">
        <div role="group" aria-label="Reconstruction">
          {cases.map(({ name }, i) => (
            <button key={name} aria-pressed={i === selected} onClick={() => select(i)}>
              {name}
            </button>
          ))}
        </div>
        <div className="results-figure" aria-live="polite" aria-atomic="true">
          <div className="matrix" aria-hidden="true">
            {Array.from({ length: 24 }, (_, i) => (
              <i
                key={i}
                className={
                  i < result.matched ? 'match' : i < result.matched + result.changed ? 'change' : 'unknown'
                }
              />
            ))}
          </div>
          <div className="legend">
            <span>
              <i className="match" />
              {result.matched} matched
            </span>
            <span>
              <i className="change" />
              {result.changed} changed
            </span>
            <span>
              <i className="unknown" />
              {result.unresolved} unresolved
            </span>
          </div>
          <p>
            <b>{result.verdict}.</b> {result.detail}
          </p>
        </div>
      </div>
    </div>
  )
}
