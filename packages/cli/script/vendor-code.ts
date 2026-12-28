// Packages under a vendor's own terms must not be inside the program: the user adds them if they want them.
const VENDOR = /node_modules\/@anthropic-ai\/claude-agent-sdk/

export function verifyNoVendorCode(inputs: Record<string, unknown>) {
  const found = Object.keys(inputs).filter((file) => VENDOR.test(file.replaceAll("\\", "/")))
  if (found.length > 0) throw new Error(`vendor code would be shipped:\n  ${found.slice(0, 5).join("\n  ")}`)
}
