if (window.parent !== window) {
  // An update waits while someone uses the page or has typed something. Only that fact leaves the frame.
  let last = 0, typed = false
  const text = node => node?.matches?.('textarea, select, [contenteditable=""], [contenteditable=true], input:not([type=button], [type=submit], [type=range], [type=checkbox], [type=radio])')
  const drafts = new Set()
  function tell() {
    for (const node of drafts) if (!node.isConnected || !(node.value ?? node.textContent)) drafts.delete(node)
    const typing = drafts.size > 0
    if (typing === typed && Date.now() - last < 2000) return
    last = Date.now()
    typed = typing
    window.parent.postMessage({ type: 'artifact.active', typing }, '*')
  }
  document.addEventListener('input', ({ target }) => { if (text(target)) drafts.add(target) }, true)
  // Values settle after the event.
  for (const type of ['pointerdown', 'pointermove', 'keydown', 'input', 'wheel', 'touchmove', 'submit']) {
    document.addEventListener(type, () => setTimeout(tell), { capture: true, passive: true })
  }
}
