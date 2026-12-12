export async function get<T>(path: string): Promise<T> {
  const response = await fetch(path, { cache: 'no-store' })
  if (!response.ok) throw Error(`Request failed (${response.status}).`)
  return response.json()
}

export async function warnings(path: string) {
  return (await get<{ warnings: string[] }>(path)).warnings
}
