import { useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { JsonDisplay } from "@/components/McpToolCall";
import type { AgentActivityEvent } from "@/data/Conversation";

type ActivityMetadata = {
  rawResult?: unknown;
  /** Set by the backend when rawResult was cut for the conversation snapshot. */
  aipp_view_compacted?: boolean;
  /** Set by the backend when output was cut for the conversation snapshot. */
  aipp_output_truncated?: boolean;
} | null | undefined;

/** Snapshots carry a compacted copy of large records; the stored activity is read only when asked for. */
function useStoredActivity(activity: AgentActivityEvent) {
  const [stored, setStored] = useState<AgentActivityEvent | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const load = async () => {
    if (stored || loading) return;
    setLoading(true);
    setError(null);
    try {
      const found = await invoke<AgentActivityEvent | null>("get_agent_activity_detail", {
        messageId: activity.response_message_id,
        itemId: activity.item_id,
      });
      if (!found) throw new Error(`消息 ${activity.response_message_id} 里没有执行记录 ${activity.item_id}`);
      setStored(found);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setLoading(false);
    }
  };
  return { stored, loading, error, load };
}

/** Native data is available on demand without filling the transcript with JSON. */
export function ActivityRawDetails({ activity }: { activity: AgentActivityEvent }) {
  const metadata = activity.metadata as ActivityMetadata;
  const compacted = metadata?.aipp_view_compacted === true;
  const { stored, error, load } = useStoredActivity(activity);
  if (activity.input == null && metadata?.rawResult === undefined) return null;
  const source = stored ?? activity;
  return (
    <details
      className="text-xs text-muted-foreground"
      onToggle={event => { if (compacted && event.currentTarget.open) void load(); }}
    >
      <summary className="cursor-pointer">参数与原始结果</summary>
      {compacted && !stored ? (
        <div className="mt-1">
          {error ? <span className="text-destructive">读取完整结果失败：{error}（收起后再展开可重试）</span> : "正在读取完整结果…"}
        </div>
      ) : (
        <JsonDisplay
          content={JSON.stringify({ input: source.input, result: (source.metadata as ActivityMetadata)?.rawResult }, null, 2)}
          maxHeight="288px"
          className="mt-1"
        />
      )}
    </details>
  );
}

export function ActivityTextDetails({ activity }: { activity: AgentActivityEvent }) {
  const truncated = (activity.metadata as ActivityMetadata)?.aipp_output_truncated === true;
  const { stored, loading, error, load } = useStoredActivity(activity);
  const shown = stored ?? activity;
  return (
    <>
      {shown.output && <pre className="text-xs whitespace-pre-wrap break-words max-h-80 overflow-auto">{shown.output}</pre>}
      {truncated && !stored && (
        <button
          type="button"
          className="self-start text-xs text-muted-foreground underline-offset-2 hover:underline disabled:opacity-60"
          disabled={loading}
          onClick={() => void load()}
        >
          {loading ? "正在读取完整输出…" : error ? `读取完整输出失败：${error}，点击重试` : "显示完整输出"}
        </button>
      )}
      {shown.error && shown.error !== shown.output && (
        <div className="text-xs text-destructive whitespace-pre-wrap break-words">{shown.error}</div>
      )}
      <ActivityRawDetails activity={shown} />
    </>
  );
}
