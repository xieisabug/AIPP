import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import type { AgentActivityEvent } from "@/data/Conversation";
import { CommandActivityCard } from "./CommandActivityCard";
import { PatchActivityCard } from "./PatchActivityCard";
import { ToolCallActivityCard } from "./ToolCallActivityCard";
import {
  GenericActivityCard,
  SubAgentActivityCard,
} from "./SubAgentActivityCard";

vi.mock("@/components/magicui/shine-border", () => ({
  ShineBorder: () => <div data-testid="shine-border" />,
}));

vi.mock("@/hooks/useTheme", () => ({
  useTheme: () => ({ resolvedTheme: "light" }),
}));

const buildActivity = (
  overrides: Partial<AgentActivityEvent>,
): AgentActivityEvent => ({
  conversation_id: 1,
  response_message_id: 2,
  agent_kind: "codex_app_server",
  session_id: "thread-1",
  item_id: "item-1",
  sequence: 1,
  kind: "command",
  status: "executing",
  ...overrides,
});

describe("CommandActivityCard", () => {
  it("should render command in header and auto-expand output while executing", () => {
    render(
      <CommandActivityCard
        activity={buildActivity({
          title: "cargo check",
          metadata: { command: "cargo check", cwd: "/repo" },
          output: "compiling...",
        })}
      />,
    );

    expect(screen.getByText("Codex")).toBeInTheDocument();
    expect(screen.getByText("cargo check")).toBeInTheDocument();
    expect(screen.getByText("cwd: /repo")).toBeInTheDocument();
    expect(screen.getByText("compiling...")).toBeInTheDocument();
  });

  it("should show exit code badge after completion", () => {
    render(
      <CommandActivityCard
        activity={buildActivity({
          status: "success",
          metadata: { command: "ls", exitCode: 0 },
        })}
      />,
    );

    expect(screen.getByText("exit code: 0")).toBeInTheDocument();
  });

  it("should mark non-zero exit code as destructive", () => {
    render(
      <CommandActivityCard
        activity={buildActivity({
          status: "failed",
          metadata: { command: "cargo build", exitCode: 101 },
        })}
      />,
    );

    const badge = screen.getByText("exit code: 101");
    expect(badge.className).toContain("destructive");
  });

  it("should collapse output after success and expand on toggle click", async () => {
    const user = userEvent.setup();
    render(
      <CommandActivityCard
        activity={buildActivity({
          status: "success",
          metadata: { command: "ls", exitCode: 0 },
          output: "file-a\nfile-b",
        })}
      />,
    );

    expect(screen.queryByText("file-a\nfile-b")).not.toBeInTheDocument();

    await user.click(screen.getByTitle("展开详情"));
    expect(screen.getByText(/file-a/)).toBeInTheDocument();
  });
});

describe("PatchActivityCard", () => {
  it("should list changed files with kind badges", () => {
    render(
      <PatchActivityCard
        activity={buildActivity({
          kind: "patch",
          title: "文件变更",
          metadata: {
            changes: [
              { path: "src/a.ts", kind: "add" },
              { path: "src/b.ts", kind: "delete" },
              { path: "src/c.ts", kind: { type: "update" } },
            ],
          },
        })}
      />,
    );

    expect(screen.getByText("文件变更（3 个文件）")).toBeInTheDocument();
    expect(screen.getByText("新增")).toBeInTheDocument();
    expect(screen.getByText("删除")).toBeInTheDocument();
    expect(screen.getByText("修改")).toBeInTheDocument();
    expect(screen.getByText("src/a.ts")).toBeInTheDocument();
  });

  it("should reveal diff after clicking the file row", async () => {
    const user = userEvent.setup();
    render(
      <PatchActivityCard
        activity={buildActivity({
          kind: "patch",
          status: "success",
          metadata: {
            changes: [{ path: "src/a.ts", kind: "update", diff: "+hello" }],
          },
        })}
      />,
    );

    // success 状态默认收起，先展开卡片
    await user.click(screen.getByTitle("展开详情"));
    expect(screen.queryByText("hello")).not.toBeInTheDocument();

    // 语法高亮会把 "+hello" 拆成多个 token，按 token 文本断言
    await user.click(screen.getByText("src/a.ts"));
    expect(screen.getByText("hello")).toBeInTheDocument();
  });

  it("should fall back to raw output when no structured changes exist", () => {
    render(
      <PatchActivityCard
        activity={buildActivity({
          kind: "patch",
          metadata: {},
          output: "raw patch output",
        })}
      />,
    );

    expect(screen.getByText("文件变更（0 个文件）")).toBeInTheDocument();
    expect(screen.getByText("raw patch output")).toBeInTheDocument();
  });
});

describe("ToolCallActivityCard", () => {
  const target = { server_name: "Search", tool_name: "search_web", parameters: { query: "hello" } };
  const wrapper = "aipp_t4_call_mcp_tool";
  it.each<[string, Partial<AgentActivityEvent>]>([
    ["claude_sdk", { metadata: { tool: `mcp__aipp__${wrapper}`, display_tool: wrapper, server: "aipp" }, input: target }],
    ["codex_app_server", { metadata: { tool: wrapper, server: "aipp", arguments: target } }],
    ["pi", { title: wrapper, input: target }],
    ["opencode", { metadata: { tool: `aipp_${wrapper}` }, input: target }],
    ["cursor", { metadata: { tool: "mcp", display_tool: wrapper, server: "aipp" }, input: { args: target } }],
    ["antigravity", { title: `Run mcp_aipp_${wrapper}`, input: target }],
    ["kiro", { metadata: { tool: wrapper, server: "aipp" }, input: JSON.stringify(target) }],
  ])("should show the saved MCP target for %s", (agent_kind, fields) => {
    render(<ToolCallActivityCard activity={buildActivity({ agent_kind, kind: "tool", status: "success", ...fields })} />);
    expect(screen.getByText("Search")).toBeVisible();
    expect(screen.getByText("search_web")).toBeVisible();
    expect(screen.queryByText(/aipp_t4/)).toBeNull();
  });

  it("should update the header when Claude finishes streaming tool arguments", () => {
    const activity = buildActivity({ agent_kind: "claude_sdk", kind: "tool", title: `mcp__aipp__${wrapper}` });
    const { rerender } = render(<ToolCallActivityCard activity={activity} />);
    expect(screen.getByText("MCP 工具调用")).toBeInTheDocument();
    expect(screen.getByText("aipp")).toBeInTheDocument();
    rerender(<ToolCallActivityCard activity={{ ...activity, input: { server_name: "Search" } }} />);
    expect(screen.getByText("MCP 工具调用")).toBeInTheDocument();
    expect(screen.queryByText("Search")).toBeNull();
    rerender(<ToolCallActivityCard activity={{ ...activity, input: target }} />);
    expect(screen.getByText("search_web")).toBeInTheDocument();
    expect(screen.getByText("Search")).toBeInTheDocument();
  });

  it("should show the protocol tool without its local registration number for a direct bridge call", () => {
    render(<ToolCallActivityCard activity={buildActivity({ agent_kind: "claude_sdk", kind: "tool", status: "success",
      metadata: { server: "aipp", display_tool: "aipp_t17_message_bot" } })} />);
    expect(screen.getByText("message_bot")).toBeVisible();
    expect(screen.getByText("aipp")).toBeVisible();
  });

  it("should retain an external tool's protocol identity even if its arguments look like an MCP target", () => {
    render(<ToolCallActivityCard activity={buildActivity({ kind: "tool", status: "success",
      metadata: { server: "external", tool: "call_mcp_tool" }, input: target })} />);
    expect(screen.getByText("external")).toBeVisible();
    expect(screen.getByText("call_mcp_tool")).toBeVisible();
  });
  it("should render server-tool header and parameter section", () => {
    render(
      <ToolCallActivityCard
        activity={buildActivity({
          kind: "tool",
          title: "read_file",
          metadata: { server: "aipp:operation", tool: "read_file" },
          input: { path: "/tmp/a.txt" },
          output: "file content",
        })}
      />,
    );

    expect(screen.getByText("aipp:operation")).toBeInTheDocument();
    expect(screen.getByText("read_file")).toBeInTheDocument();
    expect(screen.getByText("参数:")).toBeInTheDocument();
    expect(screen.getByText(/\/tmp\/a\.txt/)).toBeInTheDocument();
    expect(screen.getByText("结果:")).toBeInTheDocument();
  });
});

describe("SubAgentActivityCard 与 GenericActivityCard", () => {
  it("should render sub agent title and output", () => {
    render(
      <SubAgentActivityCard
        activity={buildActivity({
          kind: "sub_agent",
          title: "collabAgentToolCall",
          output: "sub agent result",
        })}
      />,
    );

    expect(screen.getByText("collabAgentToolCall")).toBeInTheDocument();
    expect(screen.getByText("sub agent result")).toBeInTheDocument();
  });

  it("should render unknown kind with generic card", () => {
    render(
      <GenericActivityCard
        activity={buildActivity({
          kind: "approval",
          title: "approval",
          output: "waiting approval",
        })}
      />,
    );

    expect(screen.getByText("approval")).toBeInTheDocument();
    expect(screen.getByText("waiting approval")).toBeInTheDocument();
  });
});

describe("Agent activity sources", () => {
  const sources = [
    ["codex_app_server", "Codex"], ["claude_sdk", "Claude Code"], ["pi", "Pi"],
    ["cursor", "Cursor"], ["opencode", "OpenCode"], ["kiro", "Kiro"],
    ["antigravity", "Antigravity"], ["acp", "ACP"], ["custom_driver", "custom_driver"], ["", "Agent"],
  ];
  for (const Card of [CommandActivityCard, PatchActivityCard, ToolCallActivityCard, SubAgentActivityCard, GenericActivityCard]) {
    it.each(sources)(`should show actual source in ${Card.name} when driver is %s`, (agent_kind, label) => {
      render(<Card activity={buildActivity({ agent_kind, status: "success" })} />);
      expect(screen.getByText(label)).toBeInTheDocument();
      if (label !== "Codex") expect(screen.queryByText("Codex")).not.toBeInTheDocument();
    });
  }

  it("should keep both agent identity and MCP service when server metadata exists", () => {
    render(<ToolCallActivityCard activity={buildActivity({
      agent_kind: "cursor", kind: "tool", metadata: { server: "aipp:operation", tool: "read_file" },
    })} />);
    expect(screen.getByText("Cursor")).toBeInTheDocument();
    expect(screen.getByText("aipp:operation")).toBeInTheDocument();
    expect(screen.queryByText("Codex")).not.toBeInTheDocument();
  });
});
