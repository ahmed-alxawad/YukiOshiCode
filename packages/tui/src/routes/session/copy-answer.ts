/**
 * The answer `/copy N` takes. N counts back from the latest answer, so 1 (or no number) is the latest and 2 is
 * the one before it. Returns undefined for anything that is not a positive whole number.
 */
export function copyAnswerIndex(input: string | undefined): number | undefined {
  const text = input?.trim() ?? ""
  if (text === "") return 1
  if (!/^[1-9]\d*$/.test(text)) return undefined
  return Number(text)
}
