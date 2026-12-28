import { mcp } from 'shell:bridge'
import { context } from 'shell:context'
import { navigation } from 'shell:navigation'
import { session } from 'shell:session'
import { capture } from './snapshot.js'

const markup = `
  <style>
    :focus-visible { outline: 2px solid #faf5eb; outline-offset: 2px }
    dialog { color-scheme: dark; font: 15px/1.55 'Noto Sans', system-ui; color: #f1f3f7; background: #09090b; padding: 0;
      border: 1px solid #ffffff32; border-radius: 16px; width: min(440px, 92vw); box-shadow: 0 20px 80px #0008 }
    dialog::backdrop { background: #000a }
    form { padding: clamp(18px, 5vw, 28px); display: grid; gap: 16px }
    h2, p { margin: 0 }
    h2 { font: 1.8em/1.25 Dots, system-ui; color: #faf5eb }
    p { font-size: 14px; color: #c4c7cd }
    label { display: grid; gap: 6px; font-weight: 600 }
    textarea, select, button { font: 400 16px system-ui; border: 1px solid #ffffff42;
      border-radius: 10px; padding: 10px; min-height: 44px; background: #111114; color: inherit }
    textarea { resize: vertical; min-height: 100px; width: 100%; box-sizing: border-box }
    footer { display: flex; gap: 10px; justify-content: end; flex-wrap: wrap }
    button { cursor: pointer; font-size: 14px; font-weight: 600; padding: 10px 16px }
    button[type=submit] { background: #faf5eb; color: black; border-color: transparent }
    button:disabled { opacity: .6; cursor: wait }
    [role=alert] { color: #ff7a69; overflow-wrap: anywhere }
    p:empty { display: none }
  </style>
  <dialog aria-labelledby="heading">
    <form>
      <h2 id="heading">Share feedback</h2>
      <label>Category<select><option>Bug</option><option>Idea</option><option>Question</option><option>Other</option></select></label>
      <label>Message<textarea rows="5" maxlength="5000" required autofocus placeholder="What would you like us to know?"></textarea></label>
      <p>Anyone with inbox access can see your message, the page URL and a snapshot of this page. Leave out private details.</p>
      <p role="alert"></p>
      <footer><button type="button">Cancel</button><button type="submit">Send feedback</button></footer>
    </form>
  </dialog>`

function uuid() {
  if (crypto.randomUUID) return crypto.randomUUID()
  const bytes = crypto.getRandomValues(new Uint8Array(16))
  bytes[6] = (bytes[6] & 15) | 64
  bytes[8] = (bytes[8] & 63) | 128
  return Array.from(bytes, (b, i) => ([4, 6, 8, 10].includes(i) ? '-' : '') + b.toString(16).padStart(2, '0')).join('')
}

function encode(html) {
  const bytes = new TextEncoder().encode(html)
  let text = ''
  for (let i = 0; i < bytes.length; i += 32768) {
    text += String.fromCharCode(...bytes.subarray(i, i + 32768))
  }
  return btoa(text)
}

export function createFeedback({ binding = 'feedback' } = {}) {
  let active

  function open() {
    if (active) return
    const { artifactId, version, title: artifactTitle, url } = context
    const metadata = {
      artifactId, version, artifactTitle, url, route: navigation.current(),
      title: document.querySelector('title')?.closest('[data-feedback-private]') ? '' : document.title,
      viewportWidth: innerWidth, viewportHeight: innerHeight, scrollX, scrollY, timestamp: new Date().toISOString()
    }
    const id = `${artifactId}:${uuid()}`
    let snapshot
    try {
      snapshot = capture()
    } catch {
      snapshot = null
    }
    let snapshotKey
    const host = document.createElement('div')
    host.setAttribute('data-feedback-private', '')
    const root = host.attachShadow({ mode: 'open' })
    root.innerHTML = markup
    const dialog = root.querySelector('dialog')
    const message = root.querySelector('textarea')
    const category = root.querySelector('select')
    const error = root.querySelector('[role=alert]')
    const cancel = root.querySelector('[type=button]')
    const submit = root.querySelector('[type=submit]')
    const controller = new AbortController()
    const { signal } = controller

    async function call(slot, name, args) {
      const { alias, storeId } = context.store(binding, slot)
      const result = await mcp.server(alias).callTool({ name, arguments: args(storeId) }, { signal })
      if (result.isError) throw Error(result.content?.[0]?.text || `${name} failed`)
    }

    // Whoever can edit this app may have an agent session linked to it. The saved feedback counts either way.
    async function tell() {
      if (!session.current()?.link) return false
      const about = `${category.value} feedback on ${artifactTitle}, saved as ${id}`
      return session.send({ text: message.value.trim().slice(0, 4000), about: about.slice(0, 500) }).then(() => true, () => false)
    }

    function close() {
      controller.abort()
      dialog.close()
      host.remove()
      active = undefined
    }

    active = close
    cancel.onclick = close
    if (snapshot === null) {
      error.textContent = 'Could not capture this page. Close this window and try again.'
      submit.disabled = true
    }
    dialog.oncancel = event => {
      event.preventDefault()
      if (!cancel.disabled) close()
    }
    root.querySelector('form').onsubmit = async event => {
      event.preventDefault()
      if (submit.disabled) return
      if (!message.value.trim()) {
        error.textContent = 'Enter a message.'
        message.focus()
        return
      }
      error.textContent = ''
      submit.disabled = cancel.disabled = category.disabled = message.disabled = true
      submit.textContent = 'Please wait…'
      try {
        await mcp.ready()
        if (signal.aborted) return
        if (!snapshotKey) {
          const key = `${artifactId}/${uuid()}.html`
          await call('snapshots', 'put_object', storeId => ({
            key: { storeId, key }, contentType: 'text/html; charset=utf-8', data: encode(snapshot)
          }))
          snapshotKey = key
        }
        if (signal.aborted) return
        const fieldsJson = JSON.stringify({ ...metadata, snapshotKey, category: category.value, message: message.value.trim() })
        const put = { key: { collection: 'feedback', id }, fieldsJson }
        await call('submissions', 'write_batch', storeId => ({ storeId, mutations: [{ put }] }))
        dialog.innerHTML = `<form method="dialog"><h2 id="heading">Feedback sent</h2>
          <p role="status">${await tell() ? 'Your linked session has it too.' : 'Thank you for your feedback.'}</p><footer><button type="button">Done</button></footer></form>`
        const done = dialog.querySelector('button')
        done.onclick = close
        cancel.disabled = false
        done.focus()
      } catch (e) {
        error.textContent = `Could not confirm delivery. ${e.message || e}`
        submit.disabled = cancel.disabled = category.disabled = message.disabled = false
        submit.textContent = 'Retry'
        submit.focus()
      }
    }
    document.body.append(host)
    dialog.showModal()
  }

  return { open, destroy() { active?.() } }
}

export function defineFeedbackButton(name = 'feedback-button') {
  if (customElements.get(name)) return
  customElements.define(name, class extends HTMLElement {
    constructor() {
      super()
      const root = this.attachShadow({ mode: 'open' })
      root.innerHTML = `<style>button{font:inherit;color:black;background:#faf5eb;padding:.6em 1em;border:1px solid #9599a2;border-radius:10px;cursor:pointer;min-height:44px}button:focus-visible{outline:2px solid currentColor;outline-offset:-4px}</style>
        <button part="button" type="button" aria-haspopup="dialog"><slot>Feedback</slot></button>`
      root.querySelector('button').onclick = () => {
        this.feedback ??= createFeedback({ binding: this.getAttribute('binding') || 'feedback' })
        this.feedback.open()
      }
    }

    disconnectedCallback() {
      this.feedback?.destroy()
      this.feedback = undefined
    }
  })
}

export default createFeedback
