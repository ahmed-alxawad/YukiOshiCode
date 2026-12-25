import { Effect, Stream } from "effect"
import { ChildProcessSpawner } from "effect/unstable/process"

// A process whose exit code is known at once, while its output comes through a
// stream the test controls. Lets the tests pin the order of exit and output.
export const exitedWith = (output: Stream.Stream<Uint8Array>) =>
  Effect.provideService(
    ChildProcessSpawner.ChildProcessSpawner,
    ChildProcessSpawner.make(() =>
      Effect.succeed(
        ChildProcessSpawner.makeHandle({
          // Not 0: a job that signals its pid would signal this test process's whole group.
          pid: ChildProcessSpawner.ProcessId(4194303),
          exitCode: Effect.succeed(ChildProcessSpawner.ExitCode(0)),
          isRunning: Effect.succeed(false),
          kill: () => Effect.void,
          stdin: { [Symbol.for("effect/Sink/TypeId")]: Symbol.for("effect/Sink/TypeId") } as any,
          stdout: output,
          stderr: Stream.empty,
          all: output,
          getInputFd: () => ({ [Symbol.for("effect/Sink/TypeId")]: Symbol.for("effect/Sink/TypeId") }) as any,
          getOutputFd: () => Stream.empty,
          unref: Effect.succeed(Effect.void),
        }),
      ),
    ),
  )
