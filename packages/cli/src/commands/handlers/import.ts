import { Commands } from "../commands"
import { Runtime } from "../../framework/runtime"
import { importSession } from "./session/import"

// `yukioshi import` is the same as `yukioshi session import`.
export default Runtime.handler(Commands.commands.import, importSession)
