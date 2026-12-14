export function setupReader() {
  const nav = document.querySelector<HTMLElement>('#contents')!
  const toggle = document.querySelector<HTMLButtonElement>('.contents-toggle')!
  const links = Array.from(nav.querySelectorAll('a'), (link) => ({
    link,
    section: document.getElementById(link.hash.slice(1))!,
  }))
  const cases = document.querySelector<HTMLDetailsElement>('#controls details')!
  cases.open = false

  function setMenu(open: boolean) {
    if (toggle.getAttribute('aria-expanded') === String(open)) return
    toggle.setAttribute('aria-expanded', String(open))
    toggle.textContent = open ? 'Close' : 'Contents'
  }
  setMenu(false)
  toggle.addEventListener('click', () => setMenu(toggle.getAttribute('aria-expanded') !== 'true'))
  document.addEventListener('click', (event) => {
    if (event.target !== toggle) setMenu(false)
  })
  document.addEventListener('keydown', (event) => {
    if (event.key === 'Escape' && toggle.getAttribute('aria-expanded') === 'true') {
      setMenu(false)
      toggle.focus()
    }
  })
  document.addEventListener('focusin', (event) => {
    if (event.target instanceof Node && !nav.parentElement?.contains(event.target)) setMenu(false)
  })

  let current: HTMLAnchorElement | undefined
  function trackSection() {
    const marker = Math.max(108, window.innerHeight * 0.24)
    let next: HTMLAnchorElement | undefined
    for (const { link, section } of links) {
      const area = section.getBoundingClientRect()
      if (area.top <= marker && area.bottom > marker) next = link
    }
    if (current === next) return
    current?.removeAttribute('aria-current')
    next?.setAttribute('aria-current', 'location')
    current = next
  }
  window.addEventListener('scroll', trackSection, { passive: true })
  window.addEventListener('resize', trackSection)
  trackSection()

  // Local font metrics and the examples can shift a deep link during the first paint.
  const initialHash = location.hash
  document.fonts.ready.then(() => {
    if (initialHash && initialHash === location.hash) {
      document.getElementById(initialHash.slice(1))?.scrollIntoView({ behavior: 'instant' })
    }
    trackSection()
  })
}
