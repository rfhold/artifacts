export function offerPdf(port, { id, bytes, name }) {
  const fail = message => port.postMessage({ type: 'error', id, message })
  if (!navigator.userActivation.isActive) return fail('Click Save PDF to download the document.')
  if (!(bytes instanceof Uint8Array) || bytes.length > 64 * 1024 * 1024 ||
      String.fromCharCode(...bytes.subarray(0, 5)) !== '%PDF-') return fail('Invalid PDF.')
  const filename = typeof name === 'string' && /^[a-z0-9][a-z0-9-]{0,99}$/.test(name)
    ? `${name}.pdf` : 'document.pdf'
  const accepted = window.confirm(`Save ${filename} from this app?`)
  if (accepted) {
    const link = document.createElement('a')
    link.download = filename
    link.href = URL.createObjectURL(new Blob([bytes], { type: 'application/pdf' }))
    document.body.append(link)
    link.click()
    link.remove()
    setTimeout(() => URL.revokeObjectURL(link.href), 60000)
  }
  port.postMessage({ type: 'result', id, resultJson: JSON.stringify(accepted) })
}
