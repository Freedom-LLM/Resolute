import { keyFromSeed, sign } from './crypto/ed25519'
import { fromHex, toHex, utf8 } from './crypto/hex'
import { onTheShelf } from './keyShelf'

const KEPT_AS = 'resolute.device'

export function keptDevice(): string {
  try {
    return window.localStorage.getItem(KEPT_AS) ?? ''
  } catch {
    return ''
  }
}

export const CANNOT_KEEP =
  'This browser could not store its sign-in key; this device cannot stay paired. The browser user permits storage for this address, frees storage or chooses a browser profile that can retain it. Then ask the operator for a fresh link from `resolute dashboard`. If a device was already registered and is abandoned, the operator revokes that device under Settings, Devices.'

export const KEPT_IN_REACH =
  'Sign-in key kept in readable site storage: anything that can read it can sign in as this device. Open over HTTPS or on this machine to protect it.'

export function keepDevice(secret: string): void {
  try {
    window.localStorage.setItem(KEPT_AS, secret)
  } catch {
    throw new Error(CANNOT_KEEP)
  }
}

const KEY_KEPT_AS = 'resolute.device_key'
const KEY_PREPARED_AS = 'resolute.device_key.prepared'
const HELD_OUT_OF_REACH_AS = 'resolute.device_key.held'
const KEPT_ON_THE_SHELF = 'sign-in'
const PREPARED_ON_THE_SHELF = 'sign-in.prepared'

type ShelvedKey = { key: CryptoKey; publicKey: string; algorithm: 'Ed25519' | 'ECDSA' }

export type DeviceKey = { id: string; seed: string } | { id: string; shelved: true }

export function keepsTheSignInKeyOutOfReach(): boolean {
  return window.isSecureContext === true && window.crypto?.subtle !== undefined && window.indexedDB !== undefined
}

const shelf = <T,>(mode: IDBTransactionMode, work: (held: IDBObjectStore) => IDBRequest | null) => onTheShelf<T>(mode, work, CANNOT_KEEP)

function forgetTheShelvedKeys(): Promise<void> {
  if (!keepsTheSignInKeyOutOfReach()) return Promise.resolve()
  return shelf<undefined>('readwrite', (held) => {
    held.delete(PREPARED_ON_THE_SHELF)
    return held.delete(KEPT_ON_THE_SHELF)
  }).then(() => undefined, () => undefined)
}

export function forgetDevice(): Promise<void> {
  try {
    window.localStorage.removeItem(KEPT_AS)
    window.localStorage.removeItem(KEY_KEPT_AS)
    window.localStorage.removeItem(KEY_PREPARED_AS)
    window.localStorage.removeItem(HELD_OUT_OF_REACH_AS)
  } catch {
    return forgetTheShelvedKeys()
  }
  return forgetTheShelvedKeys()
}

export function keptDeviceKey(): DeviceKey | null {
  try {
    const shelved = window.localStorage.getItem(HELD_OUT_OF_REACH_AS) ?? ''
    if (shelved.length > 0 && keepsTheSignInKeyOutOfReach()) return { id: shelved, shelved: true }
    const held = JSON.parse(window.localStorage.getItem(KEY_KEPT_AS) ?? 'null') as Record<string, unknown> | null
    if (held === null || typeof held.id !== 'string' || typeof held.seed !== 'string') return null
    if (held.id.length === 0 || !/^[0-9a-f]{64}$/.test(held.seed)) return null
    return { id: held.id, seed: held.seed }
  } catch {
    return null
  }
}

async function aKeyNoScriptCanReadOut(): Promise<ShelvedKey> {
  const subtle = window.crypto.subtle
  try {
    const pair = (await subtle.generateKey({ name: 'Ed25519' }, false, ['sign', 'verify'])) as CryptoKeyPair
    return { key: pair.privateKey, publicKey: toHex(new Uint8Array(await subtle.exportKey('raw', pair.publicKey))), algorithm: 'Ed25519' }
  } catch {
    const pair = await subtle.generateKey({ name: 'ECDSA', namedCurve: 'P-256' }, false, ['sign', 'verify'])
    return { key: pair.privateKey, publicKey: 'p256:' + toHex(new Uint8Array(await subtle.exportKey('raw', pair.publicKey))), algorithm: 'ECDSA' }
  }
}

export async function shelvedSignInKey(): Promise<string | null> {
  if (!keepsTheSignInKeyOutOfReach()) return null
  try {
    const held = await shelf<ShelvedKey>('readonly', (keys) => keys.get(PREPARED_ON_THE_SHELF))
    if (held !== undefined) return held.publicKey
    const moved = await shelf<ShelvedKey>('readonly', (keys) => keys.get(KEPT_ON_THE_SHELF))
    if (moved !== undefined) return moved.publicKey
    const made = await aKeyNoScriptCanReadOut()
    await shelf('readwrite', (keys) => keys.put(made, PREPARED_ON_THE_SHELF))
    return made.publicKey
  } catch {
    return null
  }
}

function aSeedInSiteStorage(): string {
  const seed = new Uint8Array(32)
  window.crypto.getRandomValues(seed)
  try {
    window.localStorage.setItem(KEY_PREPARED_AS, toHex(seed))
  } catch {
    throw new Error(CANNOT_KEEP)
  }
  return toHex(keyFromSeed(seed).publicKey)
}

export async function aPairingIsUnderWay(): Promise<boolean> {
  try {
    if (window.localStorage.getItem(KEY_PREPARED_AS) !== null) return true
  } catch {
    return true
  }
  if (!keepsTheSignInKeyOutOfReach()) return false
  const prepared = await shelf<unknown>('readonly', (keys) => keys.get(PREPARED_ON_THE_SHELF)).catch(() => undefined)
  return prepared !== undefined
}

export async function freshSignInKey(): Promise<string> {
  try {
    window.localStorage.removeItem(KEY_PREPARED_AS)
  } catch {
    throw new Error(CANNOT_KEEP)
  }
  if (keepsTheSignInKeyOutOfReach()) {
    await shelf<undefined>('readwrite', (keys) => {
      keys.delete(KEPT_ON_THE_SHELF)
      return keys.delete(PREPARED_ON_THE_SHELF)
    }).catch(() => undefined)
    const shelved = await shelvedSignInKey()
    if (shelved !== null) return shelved
  }
  return aSeedInSiteStorage()
}

export async function preparedSignInKey(): Promise<string> {
  const shelved = await shelvedSignInKey()
  if (shelved !== null) return shelved
  try {
    const held = window.localStorage.getItem(KEY_PREPARED_AS) ?? ''
    if (/^[0-9a-f]{64}$/.test(held)) return toHex(keyFromSeed(fromHex(held)).publicKey)
  } catch {
    throw new Error(CANNOT_KEEP)
  }
  return aSeedInSiteStorage()
}

async function shelveThePreparedKey(id: string): Promise<boolean> {
  if (!keepsTheSignInKeyOutOfReach()) return false
  let prepared: ShelvedKey | undefined
  try {
    prepared = await shelf<ShelvedKey>('readonly', (keys) => keys.get(PREPARED_ON_THE_SHELF))
  } catch {
    return false
  }
  if (prepared === undefined) {
    const moved = await shelf<ShelvedKey>('readonly', (keys) => keys.get(KEPT_ON_THE_SHELF)).catch(() => undefined)
    if (moved === undefined) return false
    window.localStorage.setItem(HELD_OUT_OF_REACH_AS, id)
    return true
  }
  await shelf('readwrite', (keys) => {
    keys.put(prepared, KEPT_ON_THE_SHELF)
    return keys.delete(PREPARED_ON_THE_SHELF)
  })
  window.localStorage.setItem(HELD_OUT_OF_REACH_AS, id)
  return true
}

export async function keepTheSignInKey(id: string): Promise<void> {
  try {
    if (await shelveThePreparedKey(id)) {
      window.localStorage.removeItem(KEY_KEPT_AS)
      window.localStorage.removeItem(KEY_PREPARED_AS)
      window.localStorage.removeItem(KEPT_AS)
      return
    }
    const seed = window.localStorage.getItem(KEY_PREPARED_AS) ?? ''
    if (seed.length === 0) throw new Error(CANNOT_KEEP)
    window.localStorage.setItem(KEY_KEPT_AS, JSON.stringify({ id, seed }))
    window.localStorage.removeItem(KEY_PREPARED_AS)
    window.localStorage.removeItem(KEPT_AS)
  } catch {
    throw new Error(CANNOT_KEEP)
  }
}

function signedHelloBytes(id: string, nonce: string, origin: string, movesTo: string | null): Uint8Array {
  const lines = ['resolute-device-hello/1', nonce, id, origin]
  return utf8((movesTo === null ? lines : [...lines, movesTo]).join('\n'))
}

export async function signedHello(key: DeviceKey, nonce: string, origin: string, movesTo: string | null = null): Promise<string> {
  const bytes = signedHelloBytes(key.id, nonce, origin, movesTo)
  if ('seed' in key) return toHex(sign(keyFromSeed(fromHex(key.seed)), bytes))
  const held = await shelf<ShelvedKey>('readonly', (keys) => keys.get(KEPT_ON_THE_SHELF))
  if (held === undefined) throw new Error(CANNOT_KEEP)
  const algorithm = held.algorithm === 'Ed25519' ? { name: 'Ed25519' } : { name: 'ECDSA', hash: 'SHA-256' }
  return toHex(new Uint8Array(await window.crypto.subtle.sign(algorithm, held.key, bytes)))
}

const DAEMON_PINNED_AS = 'resolute.daemon_identity'

export function pinnedIdentity(): string | null {
  try {
    const held = window.localStorage.getItem(DAEMON_PINNED_AS) ?? ''
    return /^[0-9a-f]{64}$/.test(held) ? held : null
  } catch {
    return null
  }
}

export function pinIdentity(key: string): void {
  try {
    window.localStorage.setItem(DAEMON_PINNED_AS, key)
  } catch {
    return
  }
}
