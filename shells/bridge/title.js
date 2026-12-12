if (window.parent !== window) {
  const fallback = document.title
  let previous
  const sync = () => {
    const title = document.title.trim() || fallback
    if (title === previous) return
    previous = title
    window.parent.postMessage({ type: 'artifact.title', title }, '*')
  }
  new MutationObserver(sync).observe(document.head, {
    childList: true, characterData: true, subtree: true,
  })
  sync()
}
