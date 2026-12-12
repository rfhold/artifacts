export interface FileEditorProps {
  path: string
  label?: string
  value?: string
  readonly?: boolean
  onchange?: (value: string) => void
  onlink?: (href: string) => void
  resolveImage?: (src: string) => string
}
