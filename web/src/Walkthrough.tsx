import { useState } from 'react'
import { ArrowRight } from 'runeicons-react/icons/ArrowRight'
import { ArrowLeft } from 'runeicons-react/icons/ArrowLeft'
import { LinkPixelated } from 'runeicons-react/icons/LinkPixelated'
import { UserRoundPlusPixelated } from 'runeicons-react/icons/UserRoundPlusPixelated'
import { FileTextPixelated } from 'runeicons-react/icons/FileTextPixelated'
import { CopyButton } from './Colophon'
import './walkthrough.css'

export function ReferenceDemo() {
  const [renamed, setRenamed] = useState(false)
  const [target, setTarget] = useState(1)
  const name = renamed ? 'Acme North' : 'Acme'
  const customers = [
    { name: 'Acme', note: 'First customer' },
    { name, note: 'Call Friday' },
  ]
  return (
    <section id="reference" className="reference scene" aria-labelledby="which">
      <div className="records">
        <div className="records-list" role="group" aria-label="Choose a Grist reference">
          {customers.map((customer, i) => (
            <button key={i} className="record" aria-pressed={target === i} onClick={() => setTarget(i)}>
              <UserRoundPlusPixelated size={32} />
              <span>
                <b>{customer.name}</b>
                {customer.note}
              </span>
              {target === i && <LinkPixelated size={30} />}
            </button>
          ))}
        </div>
        <div className="task-record" aria-live="polite">
          <FileTextPixelated size={40} />
          <b>Prepare estimate</b>
          <div>
            Notion <strong>{name}</strong>
          </div>
          <div>
            Grist <strong key={customers[target].name}>{customers[target].name}</strong>
          </div>
        </div>
      </div>
      <div className="explain">
        <h2 id="which">Which Acme?</h2>
        <p>
          Two customers share a name. The task belongs to the one whose note says &quot;Call Friday&quot;.
          Choose a customer in Grist, then rename the second record to see which link follows it.
        </p>
        <button className="primary" onClick={() => setRenamed(!renamed)}>
          {renamed ? 'Undo rename' : 'Rename to Acme North'}
        </button>
        <p className="outcome" role="status">
          {target === 1
            ? renamed
              ? 'Both links followed the new name. They point to the same customer.'
              : 'The record IDs agree. Both links point to the second customer.'
            : renamed
              ? 'The Grist task still shows Acme. It points to the first customer.'
              : 'The names agree, but the record IDs differ. Try the rename.'}
        </p>
        <a href="#controls">
          Compare the paper's results <ArrowRight size={18} />
        </a>
      </div>
    </section>
  )
}

const stages = [
  {
    name: 'Build',
    title: 'Build the local CLI.',
    detail:
      'Start in the Uncede repository with Rust 1.89 or newer. The demo uses two sample databases from the test suite. It needs no Notion account.',
    command: 'cargo build --release --locked --workspace',
    output: 'target/release/uncede',
  },
  {
    name: 'Import',
    title: 'Keep the source evidence.',
    detail:
      'Import the synthetic Customers and Tasks example. Uncede keeps the recorded responses and their origin so a later check can tell where the data came from.',
    command:
      'target/release/uncede capture import crates/capture/tests/fixtures/customers-tasks/capture.json --out captures/demo',
    output: '8 synthetic observations',
  },
  {
    name: 'Inspect',
    title: 'Check the capture.',
    detail:
      'Read the capture and verify its integrity before planning the move. The fixture includes two customers with the same name, one task and a doubling formula.',
    command: 'target/release/uncede inspect --capture captures/demo',
    output: 'Capture integrity verified',
  },
  {
    name: 'Assess',
    title: 'Decide what to check.',
    detail:
      'Uncede saves the migration plan and the behavior it must check. This example is ready to migrate. Checking the result still requires a private Grist destination.',
    command:
      'target/release/uncede assess --capture captures/demo --out runs/demo --destination-row-order source-id',
    output: '24 checks planned',
  },
] as const

export function Walkthrough() {
  const [step, setStep] = useState(0)
  const current = stages[step]
  return (
    <section id="walkthrough" className="walkthrough scene" aria-labelledby="run">
      <div className="explain">
        <h2 id="run">Try it locally.</h2>
        <p>Follow the example from the repository. The commands stop before anything is written to Grist.</p>
        <a href="https://github.com/qvost/uncede#build-and-try-a-synthetic-fixture">
          Full setup guide <ArrowRight size={18} />
        </a>
      </div>
      <div className="tutorial">
        <div role="group" aria-label="CLI step" className="switches">
          {stages.map(({ name }, i) => (
            <button key={name} aria-pressed={i === step} onClick={() => setStep(i)}>
              {name}
            </button>
          ))}
        </div>
        <div className="terminal" aria-live="polite">
          <h3>{current.title}</h3>
          <p>{current.detail}</p>
          <div className="command">
            <code>{current.command}</code>
            <CopyButton text={current.command} name="command" />
          </div>
          <div className="step-end">
            <span>{current.output}</span>
            <div>
              <button disabled={!step} aria-label="Previous step" onClick={() => setStep(step - 1)}>
                <ArrowLeft size={23} />
              </button>
              <button
                disabled={step === stages.length - 1}
                aria-label="Next step"
                onClick={() => setStep(step + 1)}
              >
                <ArrowRight size={23} />
              </button>
            </div>
          </div>
        </div>
      </div>
    </section>
  )
}
