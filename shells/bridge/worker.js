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
  event.waitUntil(display(event.data).catch(() => {}))
})

async function display(data) {
  const { delivery } = data.json()
  if (typeof delivery !== 'string') return
  const subscription = await self.registration.pushManager.getSubscription()
  if (!subscription) return
  const response = await fetch('/_pwa/delivery', {
    method: 'POST', credentials: 'same-origin', redirect: 'error', cache: 'no-store',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ delivery, endpoint: subscription.endpoint }),
  })
  if (!response.ok) return
  const { system, title, body, url, tag, icon } = await response.json()
  if (system === true) {
    return self.registration.showNotification('Artifacts', {
      body: 'Notifications paused. Open to review access.',
      tag: 'artifacts-access', data: { system: true },
    })
  }
  return self.registration.showNotification(title, {
    body, tag: tag ? `app:${tag}` : undefined, icon: localURL(icon) || '/_pwa/192.png', data: { url: localURL(url) },
  })
}

self.addEventListener('notificationclick', event => {
  event.notification.close()
  if (event.notification.data?.system === true) {
    event.waitUntil(self.clients.openWindow(`${self.location.origin}/_pwa/review`))
    return
  }
  const target = localURL(event.notification.data?.url) || `${self.location.origin}/`
  event.waitUntil(self.clients.matchAll({ type: 'window' }).then(windows => {
    const existing = windows.find(client => client.url === target)
    return existing ? existing.focus() : self.clients.openWindow(target)
  }))
})
