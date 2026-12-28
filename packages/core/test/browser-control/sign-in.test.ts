import { describe, expect, test } from "bun:test"
import { InMemoryKeychainStore } from "../../src/credential/keychain.js"
import { LoginError, saveLogin } from "../../src/browser-control/login.js"
import { settingsOf } from "../../src/browser-control/settings.js"
import { fillSignIn, type SignInBrowser } from "../../src/browser-control/sign-in.js"

// Fake password only; the keychain is a fake too.
const PASSWORD = "fake-pass-7731"

// The test-only switch (fillSignIn's options): the product never passes it.
const ON = { enabled: true }

class FakeBrowser implements SignInBrowser {
  calls: Array<{ origin: string; password: string; username?: string }> = []
  fail: string | undefined
  login(origin: string, password: string, username?: string): Promise<void> {
    this.calls.push({ origin, password, username })
    return this.fail === undefined ? Promise.resolve() : Promise.reject(new Error(this.fail))
  }
}

describe("sign in on this page (test-only switch on)", () => {
  test("gives the saved password of the exact origin to the browser and answers only filled", async () => {
    const store = new InMemoryKeychainStore()
    await saveLogin(store, "https://shop.example", { password: PASSWORD })
    const browser = new FakeBrowser()
    const answer = await fillSignIn(browser, store, "https://shop.example/", ON)
    expect(answer).toBe("filled")
    expect(browser.calls).toEqual([{ origin: "https://shop.example", password: PASSWORD }])
    expect(answer).not.toContain(PASSWORD)
  })

  test("without a saved sign-in it refuses and the browser is not asked", async () => {
    const store = new InMemoryKeychainStore()
    const browser = new FakeBrowser()
    await expect(fillSignIn(browser, store, "https://shop.example", ON)).rejects.toBeInstanceOf(LoginError)
    expect(browser.calls).toEqual([])
  })

  test("a sign-in of another port is not used for this one", async () => {
    const store = new InMemoryKeychainStore()
    await saveLogin(store, "https://shop.example", { password: PASSWORD })
    const browser = new FakeBrowser()
    await expect(fillSignIn(browser, store, "https://shop.example:8443", ON)).rejects.toBeInstanceOf(LoginError)
    expect(browser.calls).toEqual([])
  })

  test("a refusal of the browser is passed on without the password", async () => {
    const store = new InMemoryKeychainStore()
    await saveLogin(store, "https://shop.example", { password: PASSWORD })
    const browser = new FakeBrowser()
    browser.fail = "the page is not https://shop.example: nothing was typed"
    const error = await fillSignIn(browser, store, "https://shop.example", ON).catch((e) => e)
    expect(error).toBeInstanceOf(LoginError)
    expect(String(error.message)).not.toContain(PASSWORD)
  })

  test("the saved username goes to the browser with the password and never into the answer", async () => {
    const store = new InMemoryKeychainStore()
    await saveLogin(store, "https://shop.example", { username: "fake.user@example.test", password: PASSWORD })
    const browser = new FakeBrowser()
    const answer = await fillSignIn(browser, store, "https://shop.example", ON)
    expect(browser.calls).toEqual([
      { origin: "https://shop.example", password: PASSWORD, username: "fake.user@example.test" },
    ])
    expect(answer).not.toContain("fake.user")
  })

  test("a plain http address that is not this computer is refused before anything is read", async () => {
    const store = new InMemoryKeychainStore()
    const browser = new FakeBrowser()
    await expect(fillSignIn(browser, store, "http://shop.example", ON)).rejects.toBeInstanceOf(LoginError)
    expect(browser.calls).toEqual([])
  })
})

describe("the sign-in setting", () => {
  const user = {
    type: "document",
    path: "/home/user/.config/yukioshi/yukioshi.json",
    info: { browser_control: { enabled: true, sign_in: true } },
  } as const
  const project = {
    type: "document",
    path: "/work/app/yukioshi.json",
    info: { browser_control: { enabled: true, sign_in: true } },
  } as const

  test("the user's file turns it on", () => {
    expect(settingsOf([user as never], "/work/app").signIn).toBe(true)
  })

  test("a project file cannot turn it on", () => {
    expect(settingsOf([project as never], "/work/app").signIn).toBe(false)
  })

  test("off when nothing says so", () => {
    expect(settingsOf([], "/work/app").signIn).toBe(false)
  })
})

test("switched off: no request is sent and the keychain is not read", async () => {
  const store = new InMemoryKeychainStore()
  await saveLogin(store, "https://shop.example", { password: PASSWORD })
  const browser = new FakeBrowser()
  await expect(fillSignIn(browser, store, "https://shop.example")).rejects.toThrow("switched off")
  expect(browser.calls).toEqual([])
})
