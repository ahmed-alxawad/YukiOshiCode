import { describe, expect, test } from "bun:test"
import { InMemoryKeychainStore, createKeychainStore } from "../../src/credential/keychain.js"
import { LoginError, listLogins, loginFor, originOf, removeLogin, saveLogin } from "../../src/browser-control/login.js"

// Fake passwords only. The keychain is a fake too: the real one is never touched.
const PASSWORD = "fake-pass-7731"
const USER = "fake-user-552"

/** A keychain stand-in that can be told to refuse, or to keep a changed value. */
class FakeKeychain extends InMemoryKeychainStore {
  available = true
  refuse = false
  truncate = false
  writes: string[] = []
  override isAvailable() {
    return Promise.resolve(this.available)
  }
  override set(key: string, value: string) {
    this.writes.push(key)
    if (this.refuse) return Promise.reject(new Error("locked"))
    return super.set(key, this.truncate ? value.slice(0, 4) : value)
  }
}

describe("site sign-ins", () => {
  test("saves and reads back one origin, username optional", async () => {
    const store = new FakeKeychain()
    await saveLogin(store, "https://shop.example", { username: USER, password: PASSWORD })
    expect(await loginFor(store, "https://shop.example")).toEqual({ username: USER, password: PASSWORD })
    expect(await loginFor(store, "https://other.example")).toBeUndefined()
    expect(await listLogins(store)).toEqual(["https://shop.example"])
  })

  test("refuses to save when the keychain is not available, and writes nothing", async () => {
    const store = new FakeKeychain()
    store.available = false
    await expect(saveLogin(store, "https://shop.example", { password: PASSWORD })).rejects.toBeInstanceOf(LoginError)
    expect(store.writes).toEqual([])
  })

  test("refuses when the keychain refuses the write, and keeps nothing", async () => {
    const store = new FakeKeychain()
    store.refuse = true
    await expect(saveLogin(store, "https://shop.example", { password: PASSWORD })).rejects.toBeInstanceOf(LoginError)
    expect(await loginFor(store, "https://shop.example")).toBeUndefined()
    expect(await listLogins(store)).toEqual([])
  })

  test("refuses when the keychain does not keep the value it was given", async () => {
    const store = new FakeKeychain()
    store.truncate = true
    await expect(saveLogin(store, "https://shop.example", { password: PASSWORD })).rejects.toBeInstanceOf(LoginError)
    expect(await loginFor(store, "https://shop.example")).toBeUndefined()
  })

  test("error text never carries the password or the username", async () => {
    const store = new FakeKeychain()
    store.refuse = true
    const error = await saveLogin(store, "https://shop.example", { username: USER, password: PASSWORD }).catch((e) => e)
    expect(String(error.message)).not.toContain(PASSWORD)
    expect(String(error.message)).not.toContain(USER)
  })

  test("remove deletes the entry and the index item", async () => {
    const store = new FakeKeychain()
    await saveLogin(store, "https://shop.example", { password: PASSWORD })
    await removeLogin(store, "https://shop.example")
    expect(await loginFor(store, "https://shop.example")).toBeUndefined()
    expect(await listLogins(store)).toEqual([])
  })

  test("only https, or http to this computer, and only an origin", () => {
    expect(originOf("https://shop.example/")).toBe("https://shop.example")
    expect(originOf("https://shop.example:8443")).toBe("https://shop.example:8443")
    expect(originOf("http://localhost:3000")).toBe("http://localhost:3000")
    expect(() => originOf("http://shop.example")).toThrow(LoginError)
    expect(() => originOf("ftp://shop.example")).toThrow(LoginError)
    expect(() => originOf("https://shop.example/login")).toThrow(LoginError)
    expect(() => originOf("https://user:pw@shop.example")).toThrow(LoginError)
    expect(() => originOf("not a url")).toThrow(LoginError)
  })

  test("a sign-in is not read for a different port or scheme", async () => {
    const store = new FakeKeychain()
    await saveLogin(store, "https://shop.example", { password: PASSWORD })
    expect(await loginFor(store, "https://shop.example:8443")).toBeUndefined()
    await expect(loginFor(store, "http://shop.example")).rejects.toBeInstanceOf(LoginError)
  })
})

describe("the test keychain guard", () => {
  // The real store, built with a runner that only counts calls: with the guard removed by hand nothing reaches the OS
  // keychain, and the test still fails (the refusal message is missing and the runner is called).
  test("a test is refused the real keychain before any read, write or probe", async () => {
    let calls = 0
    const runner = {
      run: async () => {
        calls++
        return { exitCode: 1, stdout: "", stderr: "" }
      },
    }
    const real = createKeychainStore({ platform: "linux", runner })
    // Other test files of one run may change NODE_ENV, which the guard reads: set it for this test and put it back.
    const environment = process.env.NODE_ENV
    process.env.NODE_ENV = "test"
    using _restore = {
      [Symbol.dispose]() {
        if (environment === undefined) delete process.env.NODE_ENV
        else process.env.NODE_ENV = environment
      },
    }
    await expect(saveLogin(real, "https://shop.example", { password: PASSWORD })).rejects.toThrow("fake keychain")
    await expect(loginFor(real, "https://shop.example")).rejects.toThrow("fake keychain")
    await expect(listLogins(real)).rejects.toThrow("fake keychain")
    await expect(removeLogin(real, "https://shop.example")).rejects.toThrow("fake keychain")
    expect(calls).toBe(0)
  })
})
