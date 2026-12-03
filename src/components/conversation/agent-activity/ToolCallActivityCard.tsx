import { Blocks } from "lucide-react";

import { JsonDisplay } from "@/components/McpToolCall";
import type { AgentActivityEvent } from "@/data/Conversation";
import { isRecord, parseJson, splitToolName } from "@/components/permission/toolCallView";
import { AgentActivityShell } from "./AgentActivityShell";
import { activitySource, isOperationActivity } from "./activitySource";
import { ActivityTextDetails } from "./ActivityDetails";

interface ToolCallActivityCardProps {
  activity: AgentActivityEvent;
}

function text(value: unknown) {
  return typeof value === "string" ? value.trim() || undefined : undefined;
}

function toDisplayString(value: unknown): string {
  if (typeof value === "string") return value;
  try {
    return JSON.stringify(value, null, 2);
  } catch {
    return String(value);
  }
}

/**
 * 工具调用活动卡片：形态对齐 MCP 工具卡片，头部为 服务-工具，
 * 展开后分区展示调用参数、执行结果与错误。
 */
export function ToolCallActivityCard({ activity }: ToolCallActivityCardProps) {
  const metadata = isRecord(activity.metadata) ? activity.metadata : {};
  const parameters = activity.input ?? metadata.arguments;
  const nativeName = text(metadata.display_tool) ?? text(metadata.tool) ?? text(activity.title) ?? "工具调用";
  const parsed = splitToolName(nativeName);
  let server = text(metadata.server) ?? parsed.server ?? (parsed.registered ? "aipp" : undefined);
  const bridge = !server || server === "aipp" || server === "MCP";
  let title = parsed.registered && !bridge ? nativeName : parsed.name;
  if (title === "call_mcp_tool" && bridge) {
    const input = activity.agent_kind === "cursor" && metadata.tool === "mcp" && isRecord(parameters)
      ? parameters.args : parameters;
    const target = typeof input === "string" ? parseJson(input) : input;
    title = "MCP 工具调用";
    if (isRecord(target)) {
      const targetTool = text(target.tool_name);
      const targetServer = text(target.server_name);
      if (targetServer && targetTool) {
        title = targetTool;
        server = targetServer;
      }
    }
  }

  return (
    <AgentActivityShell
      icon={<Blocks className="h-4 w-4 flex-shrink-0" />}
      sourceLabel={activitySource(activity)}
      title={title}
      status={activity.status}
      headerExtra={server ? <span className="text-xs text-muted-foreground truncate max-w-40" title={server}>{server}</span> : undefined}
      autoExpand={!isOperationActivity(activity)}
    >
      {isOperationActivity(activity) ? <ActivityTextDetails activity={activity} /> : <>
      {parameters != null && (
        <div className="max-w-full overflow-hidden">
          <span className="text-xs font-medium mb-1 text-muted-foreground">
            参数:
          </span>
          <JsonDisplay
            content={toDisplayString(parameters)}
            maxHeight="120px"
            className="mt-1"
          />
        </div>
      )}

      {activity.output && (
        <div className="max-w-full overflow-hidden">
          <span className="text-xs font-medium mb-1 text-muted-foreground">
            结果:
          </span>
          <JsonDisplay content={activity.output} maxHeight="288px" className="mt-1" />
        </div>
      )}

      {activity.error && (
        <div className="max-w-full overflow-hidden">
          <span className="text-xs font-medium mb-1 text-muted-foreground">
            错误:
          </span>
          <JsonDisplay content={activity.error} maxHeight="200px" className="mt-1" />
        </div>
      )}
      </>}
    </AgentActivityShell>
  );
}
