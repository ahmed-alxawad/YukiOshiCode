/**
 * Sign-ins for one website, kept in the OS keychain only. Each origin has its own entry (`site:<origin>`) and
 * an index entry lists the origins (never a secret). There is no database row and no plain-value fallback: when
 * the keychain refuses, saving fails and nothing is written anywhere else.
 *
 * Errors name the origin or the reason, never a username or a password.
 */
import { InMemoryKeychainStore, type KeychainStore } from "../credential/keychain.js"

export interface SiteLogin {
  readonly username?: string
  readonly password: string
}

export class LoginError extends Error {}

/**
 * Under a test runner, only a fake keychain (InMemoryKeychainStore, or a subclass) may hold site sign-ins. A test
 * that is given the real keychain by mistake is refused before any read or write. Production is unchanged.
 */
export function assertFakeStoreInTests(store: KeychainStore): void {
  const testing = process.env.NODE_ENV === "test" || process.env.BUN_ENV === "test"
  if (testing && !(store instanceof InMemoryKeychainStore))
    throw new LoginError("a test may only use a fake keychain: the real keychain is refused")
}

const indexAccount = "site-login:index"
const accountOf = (origin: string) => `site:${origin}`
const loopback = new Set(["localhost", "127.0.0.1", "[::1]"])

/**
 * The exact origin (scheme, host, port) a sign-in belongs to. Only https, or http to this computer (for tests and
 * local apps). A path, query, fragment or user name in the address is refused: it is not an origin.
 */
export function originOf(input: string): string {
  let url: URL
  try {
    url = new URL(input)
  } catch {
    throw new LoginError("the address is not a web address")
  }
  const local = url.protocol === "http:" && loopback.has(url.hostname)
  if (url.protocol !== "https:" && !local)
    throw new LoginError("only https, or http to this computer, can have a sign-in")
  if (url.username || url.password || url.search || url.hash || (url.pathname !== "/" && url.pathname !== ""))
    throw new LoginError("give only the origin (scheme, host and port), without a path")
  return url.origin
}

async function readIndex(store: KeychainStore): Promise<string[]> {
  const raw = await store.get(indexAccount)
  if (!raw) return []
  try {
    const value: unknown = JSON.parse(raw)
    return Array.isArray(value) ? value.filter((item): item is string => typeof item === "string") : []
  } catch {
    return []
  }
}

async function writeIndex(store: KeychainStore, origins: readonly string[]): Promise<void> {
  await store.set(indexAccount, JSON.stringify([...new Set(origins)].sort()))
}

/** Saves the sign-in of an origin. Refused, with nothing written, when the keychain does not answer or does not keep it. */
export async function saveLogin(store: KeychainStore, origin: string, login: SiteLogin): Promise<void> {
  assertFakeStoreInTests(store)
  const exact = originOf(origin)
  if (!(await store.isAvailable())) throw new LoginError("the keychain is not available; the sign-in was not saved")
  const value = JSON.stringify({ username: login.username ?? "", password: login.password })
  try {
    await store.set(accountOf(exact), value)
    if ((await store.get(accountOf(exact))) !== value) throw new Error("read back differs")
    await writeIndex(store, [...(await readIndex(store)), exact])
  } catch {
    await store.delete(accountOf(exact)).catch(() => undefined)
    throw new LoginError(`the keychain did not keep the sign-in for ${exact}; nothing was saved`)
  }
}

/** The sign-in of an origin, or undefined. A value that does not read back as a sign-in counts as none. */
export async function loginFor(store: KeychainStore, origin: string): Promise<SiteLogin | undefined> {
  assertFakeStoreInTests(store)
  const exact = originOf(origin)
  const raw = await store.get(accountOf(exact))
  if (!raw) return undefined
  try {
    const value = JSON.parse(raw) as { username?: unknown; password?: unknown }
    if (typeof value.password !== "string") return undefined
    return {
      username: typeof value.username === "string" && value.username ? value.username : undefined,
      password: value.password,
    }
  } catch {
    return undefined
  }
}

/** The origins that have a sign-in. Never the names or passwords. */
export async function listLogins(store: KeychainStore): Promise<string[]> {
  assertFakeStoreInTests(store)
  return readIndex(store)
}

/** Removes the sign-in of an origin and its index entry. */
export async function removeLogin(store: KeychainStore, origin: string): Promise<void> {
  assertFakeStoreInTests(store)
  const exact = originOf(origin)
  await store.delete(accountOf(exact))
  await writeIndex(
    store,
    (await readIndex(store)).filter((item) => item !== exact),
  )
}
