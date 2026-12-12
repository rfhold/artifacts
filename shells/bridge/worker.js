self.addEventListener('install', event => event.waitUntil(self.skipWaiting()))
self.addEventListener('activate', event => event.waitUntil(self.clients.claim()))

function localURL(value) {
  if (typeof value !== 'string' || !value) return
  try {
    const url = new URL(value, self.location.origin)
    if (url.origin === self.location.origin && url.protocol === self.location.protocol &&
        !url.username && !url.password) return url.href
  } catch {}
}

self.addEventListener('push', event => {
  const { title, body, url, tag, icon } = event.data.json()
  event.waitUntil(self.registration.showNotification(title, {
    body, tag, icon: localURL(icon) || '/_pwa/192.png', data: { url: localURL(url) },
  }))
})

self.addEventListener('notificationclick', event => {
  event.notification.close()
  const target = localURL(event.notification.data?.url) || `${self.location.origin}/`
  event.waitUntil(self.clients.matchAll({ type: 'window' }).then(windows => {
    const existing = windows.find(client => client.url === target)
    return existing ? existing.focus() : self.clients.openWindow(target)
  }))
})
