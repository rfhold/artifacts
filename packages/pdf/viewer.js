export async function mountPdfViewer(host, bytes, options = {}) {
  options.signal?.throwIfAborted()
  if (!(bytes instanceof Uint8Array) || !bytes.length || bytes.length > 64 * 1024 * 1024) {
    throw new Error('Invalid PDF size.')
  }
  const { mount } = await import('./mount.js')
  return mount(host, bytes, options)
}
