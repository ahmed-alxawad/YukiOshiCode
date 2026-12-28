import { Commands } from "../commands"
import { Runtime } from "../../framework/runtime"
import { exportSession } from "./session/export"

// `yukioshi export` is the same as `yukioshi session export`.
export default Runtime.handler(Commands.commands.export, exportSession)
