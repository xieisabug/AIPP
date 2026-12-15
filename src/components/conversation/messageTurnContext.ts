import { createContext, useContext } from "react";

// 由消息列表按用户发言划分轮次。独立使用的卡片沿用各自的默认展开状态。
export const MessageTurnContext = createContext<boolean | undefined>(undefined);

export const useIsLatestMessageTurn = (fallback = true) => useContext(MessageTurnContext) ?? fallback;
