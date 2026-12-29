// Generator for the text goldens: width.json, wrap.json and markdown.json.
// Bun.stringWidth and the OpenTUI renderer (@opentui/core 0.9.18) are the reference.
// The imports resolve from the folder the script runs in, so copy this file to a folder
// where @opentui/core, string-width and strip-ansi are installed, then run:
//   bun make.ts <output dir>
// and copy the JSON files back into this folder. Every input is made-up text.
import { mkdirSync, writeFileSync } from "node:fs"
import { join } from "node:path"
import { createTestRenderer } from "@opentui/core/testing"
import { MarkdownRenderable, SyntaxStyle, TextRenderable } from "@opentui/core"

const out = process.argv[2] ?? "."
mkdirSync(out, { recursive: true })

const WIDTH_INPUTS: string[] = [
  "",
  "hello world",
  "tab\there",
  "\u0007bell",
  "line\nbreak",
  "\u001b[31mred\u001b[0m text",
  "\u001b]8;;https://example.test\u0007link\u001b]8;;\u0007",
  "\u4e2d\u6587\u5b57",
  "a\u4e2db",
  "\uff21\uff22\uff23",
  "\u3042\u3044\u3046",
  "e\u0301",
  "a\u0308\u0323",
  "\u0915\u094d\u0937",
  "\u{1F600}",
  "\u{1F44D}\u{1F3FD}",
  "\u{1F468}\u200D\u{1F469}\u200D\u{1F467}",
  "\u{1F1EF}\u{1F1F5}\u{1F1FA}\u{1F1F8}",
  "\u{1F1EF}\u{1F1F5}x",
  "\u2764\uFE0F",
  "\u2764",
  "\u2705",
  "\u26A0\uFE0F warn",
  "1\u20E3",
  "\u00e9\u00e8\u00ea",
  "\u0000\u0001\u007f",
  "\u0080\u009f",
  "\u200B zero\u200Bwidth",
  "\u00AD soft\u00AD",
  "\u0E01\u0E33",
  "\u{1D400}\u{1D401}",
  "\u2500\u2502\u250C",
  "\u2026\u2014\u201C",
  "\uFF01\uFF1F",
  "\u{1F9D1}\u200D\u{1F4BB} dev",
  "\u{1F3F3}\uFE0F\u200D\u{1F308}",
  "\u{1F600}\u{1F600}\u{1F600}",
  "ascii only line with some words in it",
  "\u{10FFFD}",
  "\u0301",
  "x\u0301\u0302\u0303",
]

const widths = WIDTH_INPUTS.map((input) => ({ input, width: Bun.stringWidth(input) }))
writeFileSync(join(out, "width.json"), JSON.stringify(widths, null, 1) + "\n")

const WRAP_INPUTS: string[] = [
  "The quick brown fox jumps over the lazy dog.",
  "short",
  "averyveryveryverylongwordthatdoesnotfit in a row",
  "  leading and trailing spaces  ",
  "two  spaces   between words here",
  "\u4e2d\u6587\u5b57\u4e0d\u4f1a\u88ab\u5207 mixed with ascii words \u6587\u5b57",
  "emoji \u{1F600}\u{1F600}\u{1F600}\u{1F600} wrap here and there",
  "line one\nline two is a bit longer than the width\n\nafter an empty line",
  "tabs\tand\tmore\ttext to see how tabs count",
  "punctuation-heavy text: (a), [b], {c}; d/e/f?",
  "e\u0301 combining marks e\u0301e\u0301e\u0301 keep together",
  "x".repeat(25),
  "a b c d e f g h i j k l m n o p q r s t u v w x y z",
  "\u{1F1EF}\u{1F1F5} flags \u{1F1FA}\u{1F1F8} count as wide",
]
const WIDTHS = [1, 2, 3, 5, 8, 12, 16, 20, 30]

async function wrapFrames() {
  const cases: { text: string; width: number; lines: string[] }[] = []
  for (const text of WRAP_INPUTS) {
    for (const width of WIDTHS) {
      const setup = await createTestRenderer({ width, height: 60 })
      const node = new TextRenderable(setup.renderer, { content: text, wrapMode: "word", width })
      setup.renderer.root.add(node)
      await setup.renderOnce()
      const frame = setup.captureCharFrame().split("\n").map((line) => line.trimEnd())
      while (frame.length > 0 && frame[frame.length - 1] === "") frame.pop()
      cases.push({ text, width, lines: frame })
      await setup.dispose()
    }
  }
  writeFileSync(join(out, "wrap.json"), JSON.stringify(cases, null, 1) + "\n")
  return cases.length
}

const MARKDOWN_INPUTS: string[] = [
  "# Heading one\n\nBody text under the heading.",
  "## Second level\n\n### Third level\n\n###### Sixth level",
  "Some *emphasis*, **strong** and ***both*** and `inline code`.",
  "A [link text](https://example.test/page) and a bare https://example.test/bare link.",
  "- first item\n- second item\n  - nested item\n- third item",
  "1. one\n2. two\n3. three",
  "- [ ] open task\n- [x] done task",
  "> A quoted line that is long enough to wrap around the available width of the view.\n> Second quoted line.",
  "```ts\nconst answer = 42\nconsole.log(answer)\n```",
  "```\nplain block\n  indented\n```",
  "Text before a rule.\n\n---\n\nText after a rule.",
  "| Name | Count |\n| --- | ---: |\n| apples | 3 |\n| pears | 12 |",
  "A paragraph that is long enough to need wrapping at the narrow width used by the golden frames here.",
  "Line one with a hard break  \nline two after the break.",
  "Escaped \\*stars\\* and a <br> tag and ~~struck~~ text.",
  "![alt text for the image](https://example.test/image.png)",
  "Term\n\n- item with `code` and [a link](https://example.test)",
  "# Heading\ntext right after the heading without a blank line",
  "Paragraph before a list.\n- one\n- two\n\nParagraph after the list.",
  "Paragraph before code.\n```\ncode right after\n```\nand text after the code",
  "- a\n\n- b in a loose list",
  "- item\n\n  second paragraph of the item",
  "> quoted\n\n> second quote",
  "A |pipe| in text and a * star and a_b_c words.",
  "1. first\n   continued line\n2. second\n10. tenth",
  "| Left | Center | Right |\n|:-----|:------:|------:|\n| a | b | c |\nAfter the table.",
  "~~~\ntilde fence\n~~~",
  "    indented code block\n    second line",
  "Tabs\there\tand more.",
  "",
]
const MARKDOWN_WIDTHS = [20, 40]

async function markdownFrames() {
  const cases: { content: string; width: number; lines: string[] }[] = []
  for (const content of MARKDOWN_INPUTS) {
    for (const width of MARKDOWN_WIDTHS) {
      const setup = await createTestRenderer({ width, height: 80 })
      const style = SyntaxStyle.fromStyles({ default: { fg: "#ffffff" } }, setup.renderer.nativeScene)
      const node = new MarkdownRenderable(setup.renderer, {
        content,
        syntaxStyle: style,
        conceal: true,
        width,
        tableOptions: { style: "grid", cellPaddingX: 1 },
      })
      setup.renderer.root.add(node)
      await setup.renderOnce()
      const frame = setup.captureCharFrame().split("\n").map((line) => line.trimEnd())
      while (frame.length > 0 && frame[frame.length - 1] === "") frame.pop()
      cases.push({ content, width, lines: frame })
      await setup.dispose()
    }
  }
  writeFileSync(join(out, "markdown.json"), JSON.stringify(cases, null, 1) + "\n")
  return cases.length
}

const wrapCount = await wrapFrames()
const markdownCount = await markdownFrames()
console.log(`width cases: ${widths.length}, wrap cases: ${wrapCount}, markdown cases: ${markdownCount}`)
