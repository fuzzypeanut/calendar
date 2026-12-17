import {mount as mountComponent, unmount} from 'svelte'
import Calendar from './Calendar.svelte'

declare const calendarStyles: string

export type Context = {
  organization: string
  signal: AbortSignal
  user?: Readonly<{actorId: string}>
  subscribeOptionalCapabilities?(listener: (bindings: Readonly<Record<string, string>>) => void): () => void
  /** A one-shot contextual action the member chose (PRD 0042); its values are untrusted input. */
  action?: Readonly<{handler: string; values: Readonly<Record<string, unknown>>}>
  request<T>(path: string, options?: RequestInit): Promise<T>
}

export async function mount(target: HTMLElement, context: Context) {
  const stylesheet = new CSSStyleSheet()
  stylesheet.replaceSync(calendarStyles)
  const document = target.ownerDocument
  const detach = () => {
    document.adoptedStyleSheets = document.adoptedStyleSheets.filter(sheet => sheet !== stylesheet)
  }
  document.adoptedStyleSheets = [...document.adoptedStyleSheets, stylesheet]
  try {
    const instance = mountComponent(Calendar, {target, props:{context}})
    return {async unmount() { try { await unmount(instance) } finally { detach() } }}
  } catch (error) {
    detach()
    throw error
  }
}
