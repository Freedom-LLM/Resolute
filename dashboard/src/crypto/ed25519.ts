import { sha512 } from './sha512'

const P = (1n << 255n) - 19n
const L = (1n << 252n) + 27742317777372353535851937790883648493n

const mod = (a: bigint, m: bigint = P) => {
  const r = a % m
  return r >= 0n ? r : r + m
}

function power(base: bigint, exponent: bigint): bigint {
  let result = 1n
  let b = mod(base)
  let e = exponent
  while (e > 0n) {
    if (e & 1n) result = mod(result * b)
    b = mod(b * b)
    e >>= 1n
  }
  return result
}

const invert = (a: bigint) => power(a, P - 2n)

const D = mod(-121665n * invert(121666n))
const TWICE_D = mod(2n * D)

type Point = { x: bigint; y: bigint; z: bigint; t: bigint }

const BASE: Point = (() => {
  const x = 15112221349535400772501151409588531511454012693041857206046113283949847762202n
  const y = 46316835694926478169428394003475163141307993866256225615783033603165251855960n
  return { x, y, z: 1n, t: mod(x * y) }
})()

const IDENTITY: Point = { x: 0n, y: 1n, z: 1n, t: 0n }

function add(p: Point, q: Point): Point {
  const a = mod((p.y - p.x) * (q.y - q.x))
  const b = mod((p.y + p.x) * (q.y + q.x))
  const c = mod(p.t * TWICE_D * q.t)
  const d = mod(2n * p.z * q.z)
  const e = b - a
  const f = d - c
  const g = d + c
  const h = b + a
  return { x: mod(e * f), y: mod(g * h), z: mod(f * g), t: mod(e * h) }
}

function times(scalar: bigint, point: Point): Point {
  let result = IDENTITY
  let addend = point
  let k = scalar
  while (k > 0n) {
    if (k & 1n) result = add(result, addend)
    addend = add(addend, addend)
    k >>= 1n
  }
  return result
}

function littleEndian(bytes: Uint8Array): bigint {
  let n = 0n
  for (let i = bytes.length - 1; i >= 0; i--) n = (n << 8n) | BigInt(bytes[i])
  return n
}

function toLittleEndian(n: bigint, length: number): Uint8Array {
  const out = new Uint8Array(length)
  let held = n
  for (let i = 0; i < length; i++) {
    out[i] = Number(held & 0xffn)
    held >>= 8n
  }
  return out
}

function encode(point: Point): Uint8Array {
  const zInverse = invert(point.z)
  const x = mod(point.x * zInverse)
  const y = mod(point.y * zInverse)
  const out = toLittleEndian(y, 32)
  if (x & 1n) out[31] |= 0x80
  return out
}

function joined(...parts: Uint8Array[]): Uint8Array {
  const out = new Uint8Array(parts.reduce((sum, part) => sum + part.length, 0))
  let at = 0
  for (const part of parts) {
    out.set(part, at)
    at += part.length
  }
  return out
}

export type KeyPair = { scalar: bigint; prefix: Uint8Array; publicKey: Uint8Array }

export function keyFromSeed(seed: Uint8Array): KeyPair {
  if (seed.length !== 32) throw new Error('An Ed25519 seed is 32 bytes.')
  const hashed = sha512(seed)
  const head = hashed.slice(0, 32)
  head[0] &= 248
  head[31] &= 127
  head[31] |= 64
  const scalar = littleEndian(head)
  return { scalar, prefix: hashed.slice(32), publicKey: encode(times(scalar, BASE)) }
}

export function sign(key: KeyPair, message: Uint8Array): Uint8Array {
  const r = mod(littleEndian(sha512(joined(key.prefix, message))), L)
  const big = encode(times(r, BASE))
  const k = mod(littleEndian(sha512(joined(big, key.publicKey, message))), L)
  const s = mod(r + k * key.scalar, L)
  return joined(big, toLittleEndian(s, 32))
}

const ROOT_OF_MINUS_ONE = power(2n, (P - 1n) / 4n)

function decoded(bytes: Uint8Array): Point | null {
  if (bytes.length !== 32) return null
  const held = bytes.slice()
  const odd = (held[31] & 0x80) !== 0
  held[31] &= 0x7f
  const y = littleEndian(held)
  if (y >= P) return null
  const ySquared = mod(y * y)
  const xSquared = mod((ySquared - 1n) * invert(mod(D * ySquared + 1n)))
  let x = power(xSquared, (P + 3n) / 8n)
  if (mod(x * x) !== xSquared) x = mod(x * ROOT_OF_MINUS_ONE)
  if (mod(x * x) !== xSquared) return null
  if (x === 0n && odd) return null
  if ((x & 1n) === 1n) {
    if (!odd) x = P - x
  } else if (odd) {
    x = P - x
  }
  return { x, y, z: 1n, t: mod(x * y) }
}

function sameBytes(one: Uint8Array, other: Uint8Array): boolean {
  return one.length === other.length && one.every((byte, at) => byte === other[at])
}

export function verify(publicKey: Uint8Array, message: Uint8Array, signature: Uint8Array): boolean {
  if (signature.length !== 64) return false
  const key = decoded(publicKey)
  const big = decoded(signature.slice(0, 32))
  if (key === null || big === null) return false
  const s = littleEndian(signature.slice(32))
  if (s >= L) return false
  const k = mod(littleEndian(sha512(joined(signature.slice(0, 32), publicKey, message))), L)
  return sameBytes(encode(times(s, BASE)), encode(add(big, times(k, key))))
}
