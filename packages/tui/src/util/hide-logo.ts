// The home logo is shown by default. The user can hide it with YUKIOSHI_HIDE_LOGO=1
// (or true, on). Only the user's own environment counts: a project cannot switch it.
export function logoHidden(environment: Readonly<Record<string, string | undefined>> = process.env) {
  const value = environment.YUKIOSHI_HIDE_LOGO
  return value !== undefined && ["1", "true", "on"].includes(value.trim().toLowerCase())
}
