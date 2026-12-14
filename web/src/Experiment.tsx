import { useState } from 'react'
import { ArrowRight } from 'runeicons-react/icons/ArrowRight'
import { RotateCcw } from 'runeicons-react/icons/RotateCcw'

const programs = ['Always 6', 'Add 3', 'Double'] as const
const edits = [3, 7, -7, 0]

export function Experiment() {
  const [input, setInput] = useState(3)
  const [program, setProgram] = useState<(typeof programs)[number]>('Always 6')
  const [trace, setTrace] = useState(true)
  const before = input * 2
  const after = program === 'Add 3' ? input + 3 : program === 'Double' ? input * 2 : 6
  const changed = after !== before
  const status = input === 3 ? 'Same starting value' : !trace ? 'Unresolved' : changed ? 'Changed' : 'Matched'
  return (
    <section className="demo" id="demo" aria-labelledby="question">
      <div className="experiment">
        <div className="problem">
          <h2 id="question">Is the formula still working?</h2>
          <p>
            A task has an estimate of 3. Its formula doubles that to 6. Try changing the estimate and compare
            the two results.
          </p>
          <div className="controls">
            <div role="group" aria-label="Estimate">
              <span>Estimate</span>
              <div>
                {edits.map((n) => (
                  <button key={n} onClick={() => setInput(n)} aria-pressed={n === input}>
                    {n}
                  </button>
                ))}
              </div>
            </div>
            <div role="group" aria-label="Grist formula">
              <span>Grist formula</span>
              <div>
                {programs.map((p) => (
                  <button key={p} onClick={() => setProgram(p)} aria-pressed={p === program}>
                    {p}
                  </button>
                ))}
              </div>
            </div>
            <label>
              <input type="checkbox" checked={trace} onChange={(e) => setTrace(e.target.checked)} />
              Include source edit evidence
            </label>
          </div>
        </div>
        <div className="results" aria-live="polite">
          <div className="numbers">
            <div>
              Notion<strong key={'n' + before + trace}>{trace || input === 3 ? before : '?'}</strong>
            </div>
            <span aria-hidden="true">{!trace && input !== 3 ? '' : changed ? '≠' : '='}</span>
            <div>
              Grist<strong key={'g' + after}>{after}</strong>
            </div>
          </div>
          <h3>{status}</h3>
          <p>
            {input === 3
              ? 'All three formulas produce 6 at the start. Select 7 to see how they respond to an edit.'
              : !trace
                ? 'The source response is missing. The Grist result alone cannot establish a match.'
                : changed
                  ? 'The two results differ after this edit. The starting value hid the error.'
                  : 'Both formulas doubled the estimate. The results agree for this edit.'}
          </p>
          <button
            className="reset"
            onClick={() => {
              setInput(3)
              setProgram('Always 6')
              setTrace(true)
            }}
          >
            <RotateCcw size={17} />
            Reset
          </button>
        </div>
      </div>
      <footer>
        <span>Simulation based on the paper's formula example.</span>
        <a href="#research">
          Read the research <ArrowRight size={17} />
        </a>
      </footer>
    </section>
  )
}
