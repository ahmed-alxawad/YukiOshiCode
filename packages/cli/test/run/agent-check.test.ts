import { describe, expect, test } from "bun:test"
import { agentID, agentProblem } from "../../src/run/agent-check"

const agents = [
  { id: "build", name: "Build", mode: "primary" },
  { id: "plan", name: "Plan", mode: "primary" },
  { id: "goal", name: "Goal", mode: "primary" },
  { id: "reasoning", name: "Reasoning", mode: "primary" },
  { id: "research", name: "Research", mode: "primary" },
  { id: "auto", name: "Auto", mode: "primary" },
  { id: "reviewer", name: "Code Reviewer", mode: "primary" },
  { id: "explore", name: "Explore", mode: "subagent" },
  { id: "compaction", name: "Compaction", mode: "primary", hidden: true },
]

describe("run --agent", () => {
  test("the id and the display name, in any case, resolve to the id", () => {
    for (const id of ["build", "plan", "goal", "reasoning", "research", "auto", "reviewer"]) {
      const name = agents.find((agent) => agent.id === id)!.name
      expect(agentID(id, agents)).toBe(id)
      expect(agentID(name, agents)).toBe(id)
      expect(agentID(name.toUpperCase(), agents)).toBe(id)
      expect(agentID(name.toLowerCase(), agents)).toBe(id)
    }
  })

  test("a custom agent resolves by its display name with a space", () => {
    expect(agentID("code reviewer", agents)).toBe("reviewer")
  })

  test("an exact id wins over a display name", () => {
    const shadowed = [
      { id: "notes", name: "research", mode: "primary" },
      { id: "research", name: "Deep", mode: "primary" },
    ]
    expect(agentID("research", shadowed)).toBe("research")
  })

  test("two agents with the same display name are refused, not guessed", () => {
    const twins = [
      { id: "a1", name: "Writer", mode: "primary" },
      { id: "a2", name: "writer", mode: "primary" },
    ]
    expect(() => agentID("WRITER", twins)).toThrow('Agent name "WRITER" matches more than one agent: a1, a2.')
  })

  test("an unknown name lists the available names", () => {
    expect(agentProblem("nonexistent-agent", agents)).toBe(
      'Agent not found: "nonexistent-agent". Available: Build, Plan, Goal, Reasoning, Research, Auto, Code Reviewer. Run `yukioshi agent list` to see all agents, or pass one of these to --agent.',
    )
  })

  test("a subagent is refused with the reason and the choices", () => {
    expect(agentProblem("explore", agents)).toContain(
      'Only other agents can start this subagent: "explore". Available: Build, Plan, Goal, Reasoning, Research, Auto, Code Reviewer.',
    )
  })

  test("a primary agent passes", () => {
    expect(agentProblem("plan", agents)).toBeUndefined()
    expect(agentProblem("Plan", agents)).toBeUndefined()
  })
})
