// Keeps an open page in step with the agent session its owner linked to this app.
const LIMIT = 40_000

export function follow({ open, report, here, go, change }) {
  let stopped = false
  let page
  let told
  let timer
  let wake = () => {}
  let controller

  async function listen() {
    controller = new AbortController()
    const at = here()
    let quiet = setTimeout(() => controller.abort(), LIMIT)
    try {
      const response = await open(at, controller.signal)
      if ([401, 403].includes(response.status)) return stop()
      if (!response.ok) return false
      told = JSON.stringify(at)
      let buffer = ''
      for await (const chunk of response.body.pipeThrough(new TextDecoderStream())) {
        clearTimeout(quiet)
        quiet = setTimeout(() => controller.abort(), LIMIT)
        const lines = (buffer + chunk).split('\n')
        buffer = lines.pop()
        for (const line of lines) {
          const message = JSON.parse(line)
          if (message.page) { page = message.page; moved() }
          if (message.state) change(message.state)
          if (typeof message.goto === 'string') go(message.goto)
        }
      }
      return !!page
    } finally {
      clearTimeout(quiet)
      page = undefined
    }
  }

  async function run() {
    let delay = 1000
    while (!stopped) {
      const worked = await listen().catch(() => false)
      if (stopped) break
      delay = worked ? 1000 : Math.min(delay * 2, 60_000)
      await new Promise(resolve => { wake = resolve; setTimeout(resolve, delay * (.75 + Math.random() / 2)) })
    }
  }

  function moved() {
    clearTimeout(timer)
    timer = setTimeout(() => {
      const at = here()
      if (!page || JSON.stringify(at) === told) return
      told = JSON.stringify(at)
      report({ page, ...at }).catch(() => { told = undefined })
    }, 300)
  }

  function stop() {
    stopped = true
    clearTimeout(timer)
    controller?.abort()
    wake()
    change(null)
  }

  void run()
  return { moved, stop, retry: () => wake() }
}
