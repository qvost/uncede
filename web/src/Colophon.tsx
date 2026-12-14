import { useEffect, useState } from 'react'
import { ArrowUp } from 'runeicons-react/icons/ArrowUp'
import { Check } from 'runeicons-react/icons/Check'
import { Copy } from 'runeicons-react/icons/Copy'
import './colophon.css'

const localTime = new Intl.DateTimeFormat('en-US', {
  hour: 'numeric',
  minute: '2-digit',
  timeZone: 'Asia/Kathmandu',
})

function Kathmandu() {
  const [time, setTime] = useState(() => localTime.format())
  useEffect(() => {
    const timer = setInterval(() => setTime(localTime.format()), 10000)
    return () => clearInterval(timer)
  }, [])
  return <span>Kathmandu, Nepal · {time}</span>
}

export function CopyButton({ text, name }: { text: string; name: string }) {
  const [status, setStatus] = useState('')
  useEffect(() => {
    if (!status) return
    const timer = setTimeout(() => setStatus(''), 2000)
    return () => clearTimeout(timer)
  }, [status])
  async function copy() {
    try {
      await navigator.clipboard.writeText(text)
      setStatus('Copied')
    } catch {
      setStatus('Select the text to copy')
    }
  }
  return (
    <button className="copy" onClick={copy} aria-label={'Copy ' + name} title={'Copy ' + name}>
      {status === 'Copied' ? <Check size={20} /> : <Copy size={20} />}
      <span role="status">{status}</span>
    </button>
  )
}

export function Colophon() {
  const email = 'qvostwon@gmail.com'
  const [night, setNight] = useState(false)
  return (
    <footer className="colophon" id="contact" data-night={night}>
      <div className="directory">
        <div className="author">
          <a href="https://qvost.vercel.app/" className="person">
            Siddid Pandey
          </a>
          <span>Shaligram Labs</span>
          <Kathmandu />
          <div className="mail">
            <a href={'mailto:' + email}>{email}</a>
            <CopyButton text={email} name="email address" />
          </div>
        </div>
        <nav aria-label="Uncede links">
          <a href="#demo">Try the demo</a>
          <a href="#walkthrough">Quick start</a>
          <a href="#research">Research paper</a>
          <a href="https://github.com/qvost/uncede/tree/main/docs">Documentation</a>
          <a href="https://github.com/qvost/uncede">Source code</a>
        </nav>
        <nav aria-label="Siddid Pandey">
          <a href="https://qvost.vercel.app/">Portfolio</a>
          <a href="https://github.com/qvost">GitHub</a>
          <a href="https://linkedin.com/in/qvost">LinkedIn</a>
          <a href="https://x.com/qvostlost">X</a>
        </nav>
        <a className="top" href="#home">
          Back to top <ArrowUp size={21} />
        </a>
      </div>
      <div
        className="landscape"
        onPointerMove={(e) => {
          const rect = e.currentTarget.getBoundingClientRect()
          const shift = (e.clientX - rect.left) / rect.width - 0.5
          e.currentTarget.style.setProperty('--pan', shift.toFixed(3))
        }}
        onPointerLeave={(e) => e.currentTarget.style.setProperty('--pan', '0')}
      >
        <div className="sky-name" aria-hidden="true">
          Uncede
        </div>
        <button
          className="sun"
          onClick={() => setNight(!night)}
          aria-pressed={night}
          aria-label="Night sky"
          title={night ? 'Show day' : 'Show night'}
        />
        <img loading="lazy" width="2560" height="800" alt="" src="./range.webp" />
      </div>
      <div className="footnote">
        <span>© 2026 Shaligram Labs</span>
        <a href="https://github.com/qvost/uncede/blob/main/LICENSE">MIT license</a>
      </div>
    </footer>
  )
}
