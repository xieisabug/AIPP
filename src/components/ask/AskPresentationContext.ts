import { createContext } from "react";
import { isResultCardTool } from "../butler/ButlerPresentationContext";

export const AskPresentationContext = createContext(false);

export function isAskDelivery(name?: string) {
    return isResultCardTool(name) || name === "preview_file" || name === "preview_code" || name === "present_choices";
}
