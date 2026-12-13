import { verify } from './crypto/ed25519'
import { fromHex, toHex, utf8 } from './crypto/hex'

const SIGNED_AS = 'resolute-daemon-hello/1'

export const NOT_THIS_MACHINE =
  'The answer at this address is not signed by the Resolute this page signed in to, so this page neither asks for your user password nor forgets this browser here. If Resolute is restarting, the page tries again by itself. If this keeps up, something else is answering at this address: on the machine, run `resolute dashboard` and open the address it prints. That link also carries this machine\u2019s key, so opening it settles a key the owner replaced on purpose.'

export const NOT_SIGNED_HERE =
  'This browser has never had a signed answer from Resolute at this address, so after a restart this page cannot tell Resolute from anything else answering here, and it does not sign in again by itself. Reload this page, or open the address `resolute dashboard` prints on the machine.'

export type Proof = { proof: 'proved'; key: string } | { proof: 'unsigned' } | { proof: 'wrong' }

export const CHALLENGE_HEADER = 'X-Resolute-Challenge'

export function aChallenge(): string {
  if (typeof window.crypto?.getRandomValues !== 'function') return ''
  const bytes = new Uint8Array(32)
  window.crypto.getRandomValues(bytes)
  return toHex(bytes)
}

function outcomeOf(body: Record<string, unknown>): string {
  if (typeof body.nonce === 'string') return 'nonce ' + body.nonce
  if (typeof body.token === 'string' && body.token.length > 0) return 'token'
  if (body.paired === false) return 'unpaired'
  return 'refused'
}

export function proofOf(body: unknown, challenge: string, origin: string, pinned: string | null): Proof {
  const held = (body ?? {}) as Record<string, unknown>
  const daemon = (held.daemon ?? null) as { key?: unknown; signature?: unknown } | null
  if (daemon === null || typeof daemon !== 'object' || typeof daemon.key !== 'string' || typeof daemon.signature !== 'string') return { proof: 'unsigned' }
  if (!/^[0-9a-f]{64}$/.test(daemon.key) || !/^[0-9a-f]{128}$/.test(daemon.signature)) return { proof: 'wrong' }
  if (pinned !== null && pinned !== daemon.key) return { proof: 'wrong' }
  const signed = utf8([SIGNED_AS, challenge, origin, outcomeOf(held)].join('\n'))
  return verify(fromHex(daemon.key), signed, fromHex(daemon.signature)) ? { proof: 'proved', key: daemon.key } : { proof: 'wrong' }
}

export function trusted(proof: Proof, pinned: string | null, afterARestart: boolean): boolean {
  if (proof.proof === 'proved') return true
  return proof.proof === 'unsigned' && pinned === null && !afterARestart
}
