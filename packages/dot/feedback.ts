import { overlay } from './layout.ts'

function button(label: string, click: () => void) {
  const el = document.createElement('button')
  el.type = 'button'
  el.textContent = label
  el.onclick = click
  return el
}

export function toast(root: HTMLElement, message: string, undo?: () => void) {
  const el = document.createElement('div')
  const text = document.createElement('span')
  text.setAttribute('role', 'status')
  el.className = 'dot-panel dot-toast'
  const dismiss = () => el.remove()
  el.append(text)
  if (undo) el.append(button('Undo', () => { dismiss(); undo() }))
  el.append(button('Dismiss', dismiss))
  root.append(el)
  text.textContent = message
  return dismiss
}

export function confirm(root: HTMLElement, message: string, accept = 'Confirm', signal?: AbortSignal) {
  return new Promise<boolean>((resolve, reject) => {
    if (signal?.aborted) return resolve(false)
    const dialog = document.createElement('dialog')
    dialog.setAttribute('aria-label', message)
    const cancel = () => dialog.close()
    dialog.append(message, button('Cancel', cancel), button(accept, () => dialog.close('yes')))
    root.append(dialog)
    try {
      overlay(dialog, result => {
        signal?.removeEventListener('abort', cancel)
        dialog.remove()
        resolve(result === 'yes' && !signal?.aborted)
      })
      signal?.addEventListener('abort', cancel, { once: true })
    } catch (error) {
      dialog.remove()
      reject(error)
    }
  })
}

export function progress(root: HTMLElement, label: string) {
  const el = document.createElement('progress')
  el.setAttribute('aria-label', label)
  root.append(el)
  return {
    update(fraction?: number) {
      if (fraction == null) el.removeAttribute('value')
      else el.value = Math.max(0, Math.min(1, fraction))
    },
    dispose: () => el.remove(),
  }
}
