export { default as Range } from './Range.svelte'
export { default as Dial } from './Dial.svelte'
export { default as Switch } from './Switch.svelte'
export { default as Segmented } from './Segmented.svelte'

export type Control<T> = {
  label: string
  value: T
  onChange: (next: T) => void
  pending?: boolean
  disabled?: boolean
}

export type Numeric = Control<number> & {
  min?: number
  max?: number
  step?: number
  format?: (value: number) => string
  onPreview?: (next: number) => void
}
