/**
 * Tipos del modelo tal como llegan desde Rust (src-tauri/src/model.rs).
 * La validación vive en Rust: aquí solo están las formas.
 */

import type { ColorId } from './constants'

export * from './constants'

export type Platform = 'darwin' | 'linux' | 'win32'

export interface Profile {
  id: string
  name: string
  color: ColorId
  emoji: string
  notes: string
  groupId: string | null
  /** Pestañas con las que abre el perfil, en orden. Vacía = nueva pestaña. */
  tabs: string[]
  createdAt: string
  lastOpenedAt: string | null
}

export interface Group {
  id: string
  name: string
  color: ColorId
}

/* ---------- Entradas de la API ---------- */

export interface ProfileInput {
  name: string
  color: ColorId
  emoji: string
  notes?: string
  groupId?: string | null
  tabs?: string[]
}

export type ProfilePatch = Partial<ProfileInput>

/* ---------- Navegadores ---------- */

export interface BrowserCandidate {
  id: string
  name: string
  path: string
  version: string | null
  found: boolean
  /** Aviso para el usuario, por ejemplo Chromium en snap. */
  warning?: string
}

export interface BrowserState {
  candidates: BrowserCandidate[]
  /** Navegador que se usa al abrir; null si no hay ninguno. */
  selected: BrowserCandidate | null
}

/* ---------- Estado y eventos ---------- */

export interface Snapshot {
  profiles: Profile[]
  groups: Group[]
  running: string[]
}

export type ActivityKind = 'opened' | 'window' | 'closed' | 'created' | 'deleted' | 'error'

export interface ActivityEntry {
  id: number
  at: string
  kind: ActivityKind
  profileId: string | null
  /** Nombre del perfil en el momento del evento (sobrevive si se elimina). */
  profileName: string
  detail: string
}

export interface AppInfo {
  version: string
  platform: Platform
  dataDir: string
  profilesDir: string
}
