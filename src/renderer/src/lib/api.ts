import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { getCurrentWindow } from '@tauri-apps/api/window'
import type { Platform } from '@shared/model'
import type { Channel, Channels, Envelope, EventName, Events, SiloApi } from '@shared/ipc'

function detectPlatform(): Platform {
  const ua = navigator.userAgent
  if (/Mac OS X|Macintosh/.test(ua)) return 'darwin'
  if (/Windows/.test(ua)) return 'win32'
  return 'linux'
}

class ApiError extends Error {
  constructor(
    readonly code: string,
    message: string
  ) {
    super(message)
    this.name = 'SiloError'
  }
}

/** Puente con el backend en Rust: un solo comando (`silo_invoke`) y eventos de Tauri. */
export const api: SiloApi = {
  async invoke<C extends Channel>(channel: C, ...args: Channels[C]['args']) {
    const res = await invoke<Envelope<Channels[C]['result']>>('silo_invoke', { channel, args })
    if (res.ok) return res.data
    throw new ApiError(res.error.code, `${res.error.code}: ${res.error.message}`)
  },
  on<E extends EventName>(event: E, cb: (payload: Events[E]) => void) {
    // `listen` es asíncrono: si se cancela antes de registrarse, se da de baja al llegar.
    let unlisten: (() => void) | null = null
    let cancelled = false
    void listen<Events[E]>(event, (e) => cb(e.payload)).then((fn) => {
      if (cancelled) fn()
      else unlisten = fn
    })
    return () => {
      cancelled = true
      unlisten?.()
    }
  },
  platform: detectPlatform()
}

export const isMac = api.platform === 'darwin'
export const modKey = isMac ? '⌘' : 'Ctrl'
export const fileManager = isMac
  ? 'Finder'
  : api.platform === 'win32'
    ? 'el Explorador'
    : 'el gestor de archivos'

export function call<C extends Channel>(
  channel: C,
  ...args: Channels[C]['args']
): Promise<Channels[C]['result']> {
  return api.invoke(channel, ...args)
}

/** Código y mensaje legible de un error que viene del backend («CODE: mensaje»). */
export function errorInfo(err: unknown): { code: string; message: string } {
  const raw = err instanceof Error ? err.message : String(err)
  const m = raw.match(/([A-Z_]{3,}): (.*)$/s)
  if (m) return { code: m[1]!, message: m[2]!.trim() }
  return { code: 'INTERNAL', message: raw }
}

/* ---------- Ventana ---------- */

/**
 * Barra superior arrastrable: Tauri no entiende `-webkit-app-region`. Se arrastra desde el
 * fondo de `.top`, no desde sus controles; doble clic maximiza como en una barra de título.
 */
function installDragRegion() {
  const controls = 'button, input, label, kbd, a, select, textarea, [role="button"]'
  window.addEventListener('mousedown', (e) => {
    if (e.button !== 0) return
    const t = e.target instanceof Element ? e.target : null
    if (!t?.closest('.top') || t.closest(controls)) return
    const win = getCurrentWindow()
    if (e.detail === 2) void win.toggleMaximize()
    else void win.startDragging()
  })
}

/**
 * Atajos de la app en Windows y Linux, donde no hay barra de menús: salir y zoom.
 * En macOS los da el menú nativo.
 */
function installShortcuts() {
  if (isMac) return
  window.addEventListener('keydown', (e) => {
    if (!e.ctrlKey || e.altKey || e.metaKey) return
    const k = e.key
    if (k === 'q' || k === 'Q') {
      e.preventDefault()
      void call('app:quit')
    } else if (k === '+' || k === '=') {
      e.preventDefault()
      void call('app:zoom', 'in')
    } else if (k === '-') {
      e.preventDefault()
      void call('app:zoom', 'out')
    } else if (k === '0') {
      e.preventDefault()
      void call('app:zoom', 'reset')
    }
  })
}

installDragRegion()
installShortcuts()
