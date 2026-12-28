import { reducedMotion } from './motion.ts'

export function scrollShelf(shelf: HTMLElement, direction: -1 | 1) {
  shelf.scrollBy({ left: shelf.clientWidth * direction, behavior: reducedMotion() ? 'instant' : 'smooth' })
}

export function overlay(dialog: HTMLDialogElement, close?: (value: string) => void) {
  if (dialog.open) throw Error('Dialog already open')
  dialog.returnValue = ''
  dialog.showModal()
  const done = () => close?.(dialog.returnValue)
  dialog.addEventListener('close', done, { once: true })
  return () => {
    dialog.removeEventListener('close', done)
    dialog.close()
  }
}
