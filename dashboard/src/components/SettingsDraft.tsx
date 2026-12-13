import type { PageLevel } from './pageLevel'
import { createContext, useContext } from 'react'

export type Draft = {
  working: (action: () => Promise<void>) => Promise<void>
  markDirty: () => void
  register: (save: () => Promise<void>, pending: () => boolean, needed?: () => PageLevel) => () => void
}

export const SettingsDraft = createContext<Draft>({
  working: async (action) => action(),
  markDirty: () => {},
  register: () => () => {},
})

export function useMarkDirty() {
  return useContext(SettingsDraft).markDirty
}

export function useDraft() {
  return useContext(SettingsDraft)
}
