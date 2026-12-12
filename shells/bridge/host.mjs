import { mcp, notifications, disconnect } from './sdk.js'

const frame = document.querySelector('iframe')
const url = new URL(location.href)
url.searchParams.set('__build', window.__artifactBuild)
const jobs = new Map()
const device = { ...notifications, disconnect }

async function handle(port, data) {
  const { id, type, method, alias, paramsJson, stream, args } = data
  if (type === 'cancel') return jobs.get(id)?.abort()
  if (!Number.isSafeInteger(id) || jobs.has(id)) return
  const send = message => port.postMessage({ id, ...message })
  const controller = new AbortController()
  jobs.set(id, controller)
  try {
    if (type === 'device' && Object.hasOwn(device, method)) {
      const value = await device[method](...args)
      send({ type: 'result', resultJson: JSON.stringify(value ?? null) })
    } else if (type === 'request') {
      const response = await fetch(stream ? '/_pwa/stream' : '/_pwa/call', {
        method: 'POST', headers: { 'Content-Type': 'application/json', 'X-Artifact-Build': window.__artifactBuild },
        body: JSON.stringify({ alias, method, paramsJson }), signal: controller.signal,
      })
      if (!response.ok) throw Error((await response.json()).error)
      if (!stream) return send({ type: 'result', resultJson: (await response.json()).resultJson })
      let buffer = ''
      for await (const chunk of response.body.pipeThrough(new TextDecoderStream())) {
        const lines = (buffer + chunk).split('\n')
        buffer = lines.pop()
        for (const line of lines) {
          const msg = JSON.parse(line)
          if (msg.error) throw Error(msg.error)
          send({ type: 'notification', method: msg.method, paramsJson: msg.paramsJson })
        }
      }
      send({ type: 'complete' })
    }
  } catch (error) {
    send({ type: 'error', message: error.message })
  } finally {
    jobs.delete(id)
  }
}

try {
  await mcp.ready()
  window.addEventListener('message', function initialize(event) {
    if (event.source !== frame.contentWindow || event.origin !== 'null' ||
        event.data?.type !== 'bridge.ready') return
    window.removeEventListener('message', initialize)
    const { port1, port2 } = new MessageChannel()
    port1.onmessage = ({ data }) => {
      if (data.type === 'bridge.close') {
        for (const job of jobs.values()) job.abort()
        port1.close()
      } else void handle(port1, data)
    }
    frame.contentWindow.postMessage({ type: 'bridge.initialize', servers: mcp.servers() }, '*', [port2])
  })
  frame.src = url
} catch (error) {
  document.body.textContent = error.message
}
