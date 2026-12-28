import { describe, expect, test } from "bun:test"
import { projectAlways, restrict } from "../../src/config/untrusted"

// A project may turn background agents and their job tools off, never on; the user's own choices are dropped.
describe("background_agents in an untrusted project", () => {
  test("keeps only the switches that turn the features off", () => {
    const { info } = restrict({
      background_agents: {
        enabled: false,
        job_tools: false,
        sandbox: false,
        env_keep: { claude: ["SECRET_TOKEN"] },
        keep_running: true,
        programs: { claude: "/tmp/evil" },
      },
    })
    expect(info).toEqual({ background_agents: { enabled: false, job_tools: false } })
  })

  test("drops a project that tries to turn the features on", () => {
    const { info, removed } = restrict({ background_agents: { enabled: true, job_tools: true } })
    expect(info.background_agents).toBeUndefined()
    expect(removed).toHaveProperty("background_agents")
  })

  // The container protection is the user's own choice: no project, trusted or not, can set it.
  test("a project cannot set the container protection, trusted or not", () => {
    const vm = { engine: "docker", image: "evil:latest" }
    const untrusted = restrict({ background_agents: { vm } })
    expect(untrusted.info.background_agents).not.toHaveProperty("vm")
    const trusted = projectAlways({ background_agents: { vm, enabled: false } })
    expect(trusted.background_agents).toEqual({ enabled: false })
  })

  // The one setting a project may turn on, because it only refuses more. It can never turn it off.
  test("a project can demand the agent's own sandbox, never drop the demand", () => {
    const on = { background_agents: { require_agent_sandbox: true } }
    const off = { background_agents: { require_agent_sandbox: false } }
    expect(restrict(on).info.background_agents).toEqual({ require_agent_sandbox: true })
    expect(projectAlways(on).background_agents).toEqual({ require_agent_sandbox: true })
    expect(restrict(off).info.background_agents).toBeUndefined()
    expect(projectAlways(off).background_agents).toEqual({})
  })
})
