import { createRoot } from 'react-dom/client'
import { ArrowDown } from 'runeicons-react/icons/ArrowDown'
import { ArrowRight } from 'runeicons-react/icons/ArrowRight'
import { FileText } from 'runeicons-react/icons/FileText'
import { Links } from './Links'
import { Experiment } from './Experiment'
import { ControlFigure } from './ControlFigure'
import { Architecture } from './Architecture'
import { setupReader } from './reader'
import { flushSync } from 'react-dom'
import { Walkthrough, ReferenceDemo } from './Walkthrough'
import { Timing } from './Timing'
import { Colophon } from './Colophon'

const repo = 'https://github.com/qvost/uncede'

function Cover() {
  return (
    <section className="cover" aria-labelledby="name">
      <header>
        <a className="brand" href="#home">
          <img alt="" src="./mark.svg" width="38" height="36" />
          Shaligram Labs
        </a>
        <nav aria-label="Main">
          <a href="#walkthrough">Quick start</a>
          <a href="#research">Research</a>
          <a className="contact-link" href="#contact">
            Contact
          </a>
          <a href={repo + '/tree/main/docs'}>Docs</a>
          <a className="github" href={repo}>
            <img alt="" src="./github.svg" width="20" height="20" />
            GitHub
          </a>
        </nav>
      </header>
      <div className="intro">
        <div className="pitch">
          <h1 id="name">Uncede</h1>
          <p>
            Move your Notion databases to self-hosted Grist. Uncede checks which formulas and references still
            work after the move.
          </p>
          <div className="actions">
            <a className="primary" href="#demo">
              Try the demo <ArrowRight size={21} />
            </a>
            <a className="secondary" href="#research">
              <FileText size={20} />
              Read the paper
            </a>
          </div>
        </div>
        <Links />
      </div>
      <a className="down" href="#demo">
        <ArrowDown size={18} />
        Scroll to explore
      </a>
    </section>
  )
}

// The paper and all four tables live in index.html and remain readable without JS.
// Mount the interactive examples before the browser resolves an article fragment.
flushSync(() => {
  createRoot(document.getElementById('root')!).render(
    <>
      <Cover />
      <Experiment />
      <ReferenceDemo />
      <Walkthrough />
    </>,
  )
  createRoot(document.getElementById('architecture-map')!).render(<Architecture />)
  createRoot(document.getElementById('case-experiment')!).render(<ControlFigure />)
  createRoot(document.getElementById('timing-experiment')!).render(<Timing />)
  createRoot(document.getElementById('credits')!).render(<Colophon />)
})
setupReader()
