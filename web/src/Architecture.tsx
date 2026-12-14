import { useState } from 'react'
import { FileTextPixelated } from 'runeicons-react/icons/FileTextPixelated'
import { ArchivePixelated } from 'runeicons-react/icons/ArchivePixelated'
import { CodePixelated } from 'runeicons-react/icons/CodePixelated'
import { Grid3x3Pixelated } from 'runeicons-react/icons/Grid3x3Pixelated'
import { FileLockPixelated } from 'runeicons-react/icons/FileLockPixelated'
import { SearchPixelated } from 'runeicons-react/icons/SearchPixelated'
import { ClipboardListPixelated } from 'runeicons-react/icons/ClipboardListPixelated'
import { ArrowDownPixelated } from 'runeicons-react/icons/ArrowDownPixelated'
import { ArrowDownLeftPixelated } from 'runeicons-react/icons/ArrowDownLeftPixelated'
import { ArrowDownRightPixelated } from 'runeicons-react/icons/ArrowDownRightPixelated'
import { ArrowRightPixelated } from 'runeicons-react/icons/ArrowRightPixelated'

const stages = [
  {
    name: 'Notion',
    Icon: FileTextPixelated,
    href: '#route',
    more: 'Supported data',
    text: 'Uncede reads the selected databases. A missing permission can hide a related record, so an empty response alone does not prove the relation is empty.',
  },
  {
    name: 'Capture',
    Icon: ArchivePixelated,
    href: '#evidence',
    more: 'Evidence and observation intervals',
    text: 'Uncede stores original responses with the time, scope and known limits of the capture. Both the migration and the checker read these records.',
  },
  {
    name: 'Migration',
    Icon: CodePixelated,
    href: '#batches',
    more: 'Ordered native batches',
    text: 'The migration translates records, references and formulas into Grist. It saves each write request before sending it, so it can check what happened after an interruption.',
  },
  {
    name: 'Grist',
    Icon: Grid3x3Pixelated,
    href: '#identity',
    more: 'Identity checks',
    text: 'The new document is a candidate for checking. Grist can assign different row numbers. The checker verifies which source record each row represents.',
  },
  {
    name: 'Contract',
    Icon: FileLockPixelated,
    href: '#contract',
    more: 'The contract model',
    text: 'Before migration, the checker lists the behavior it will test. It reconstructs this list from the capture during evaluation and rejects a contract that differs.',
  },
  {
    name: 'Checker',
    Icon: SearchPixelated,
    href: '#independent-checker',
    more: 'Independent build and failure controls',
    text: 'The checker compares Grist with the original evidence and the contract. It derives expected results independently from the program that moved the data.',
  },
  {
    name: 'Findings',
    Icon: ClipboardListPixelated,
    href: '#controls',
    more: 'Five test cases',
    text: 'Each check gets a finding. If every required check matches, the verdict is Checked. Optional checks can still be unresolved.',
  },
] as const

export function Architecture() {
  const [selected, select] = useState(5)
  const stage = stages[selected]
  return (
    <>
      <h4>What does the checker read?</h4>
      <div className="pathways" role="group" aria-label="Explore the steps in a migration">
        {stages.map(({ name, Icon }, i) => (
          <button
            key={name}
            style={{ gridArea: name }}
            onClick={() => select(i)}
            aria-pressed={selected === i}
          >
            <Icon size={35} />
            {name}
          </button>
        ))}
        <span className="store" aria-hidden="true">
          <ArrowRightPixelated size={22} />
        </span>
        <span className="read" aria-hidden="true">
          <ArrowRightPixelated size={22} />
        </span>
        <span className="write" aria-hidden="true">
          <ArrowRightPixelated size={22} />
        </span>
        <span className="freeze" aria-hidden="true">
          <ArrowDownPixelated size={22} />
        </span>
        <span className="original" aria-hidden="true">
          <ArrowDownRightPixelated size={22} />
        </span>
        <span className="observe" aria-hidden="true">
          <ArrowDownLeftPixelated size={22} />
        </span>
        <span className="compare" aria-hidden="true">
          <ArrowRightPixelated size={22} />
        </span>
        <span className="report" aria-hidden="true">
          <ArrowRightPixelated size={22} />
        </span>
      </div>
      <div className="stage-info" aria-live="polite">
        <p key={stage.name}>{stage.text}</p>
        <a href={stage.href}>{stage.more}</a>
      </div>
    </>
  )
}
