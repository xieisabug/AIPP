import type { MCPServer, MCPServerTool } from '@/data/MCP';

export const OFFICE_EDIT_TOOL = 'office_edit';

// Use the same built-in instances as the runtime. Grouping only changes where the user manages them.
export function findOfficeToolGroup(servers: MCPServer[]) {
    const operation = servers.find(server => server.is_builtin && server.command === 'aipp:operation');
    const office = servers.find(server => server.is_builtin && server.command === 'aipp:office');
    return operation && office ? { operation, office } : undefined;
}

export function appendOfficeEditTool(
    tools: MCPServerTool[],
    office: MCPServer,
    officeTools: MCPServerTool[] | undefined,
): MCPServerTool[] {
    const edit = officeTools?.find(tool => tool.tool_name === OFFICE_EDIT_TOOL);
    if (!edit) return tools;
    return [...tools, { ...edit, is_enabled: office.is_enabled }];
}
