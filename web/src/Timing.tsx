import { useState } from 'react'
import { timingPairs } from './timingPairs'
import './timing.css'

const storage = ['root', 'tmpfs'] as const
const metrics = ['elapsed', 'cpu'] as const

export function Timing() {
  const [setup, setSetup] = useState<(typeof storage)[number]>('root')
  const [metric, setMetric] = useState<(typeof metrics)[number]>('elapsed')
  const pairs = timingPairs[setup]
  function median(build: 0 | 1) {
    return pairs.map((p) => p[metric][build]).sort((a, b) => a - b)[2]
  }
  const base = median(0),
    optimized = median(1)
  const change = (optimized / base - 1) * 100
  const limit = metric === 'cpu' ? 3600 : 7500
  return (
    <div className="control-figure timing">
      <h4>How did the two builds compare?</h4>
      <div className="options">
        <div className="switches" role="group" aria-label="Storage">
          {storage.map((key) => (
            <button key={key} aria-pressed={key === setup} onClick={() => setSetup(key)}>
              {key === 'root' ? 'Root filesystem' : 'tmpfs stores'}
            </button>
          ))}
        </div>
        <div className="switches" role="group" aria-label="Timing metric">
          {metrics.map((key) => (
            <button key={key} aria-pressed={key === metric} onClick={() => setMetric(key)}>
              {key === 'cpu' ? 'CLI CPU' : 'Elapsed time'}
            </button>
          ))}
        </div>
      </div>
      <div className="medians" aria-live="polite" aria-atomic="true">
        <div>
          Baseline median
          <strong>
            {base.toFixed(1)} <small>ms</small>
          </strong>
        </div>
        <div>
          Optimized median
          <strong>
            {optimized.toFixed(1)} <small>ms</small>
          </strong>
        </div>
        <div>
          Change
          <strong>
            {change > 0 ? '+' : ''}
            {change.toFixed(1)}%
          </strong>
        </div>
      </div>
      <div className="pairs">
        {pairs.map((row) => (
          <div key={row.pair} className="pair">
            <span>Pair {row.pair}</span>
            {row[metric].map((value, i) => (
              <div key={i} className="reading">
                <i aria-hidden="true" style={{ transform: 'scaleX(' + value / limit + ')' }} />
                <span>
                  <span className="sr-only">{i === 0 ? 'Baseline ' : 'Optimized '}</span>
                  {value.toFixed(1)}
                  <span className="sr-only"> ms</span>
                </span>
              </div>
            ))}
          </div>
        ))}
      </div>
    </div>
  )
}
