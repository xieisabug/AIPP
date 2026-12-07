export interface DisplayFormValues {
    default_home_window: string;
    theme: string;
    color_mode: string;
    user_message_markdown_render: string;
    notification_on_butler_reply: boolean;
    notification_on_completion: boolean;
    notification_on_permission: boolean;
    mobile_haptics_enabled: boolean;
    code_theme_light: string;
    code_theme_dark: string;
    merge_assistant_messages: boolean;
    show_thinking: boolean;
    preview_code_show_toolbar: boolean;
    mcp_tool_call_component_id: string;
}

export function buildDisplayFormValues(
    displayConfig?: Map<string, string>,
    experimentalConfig?: Map<string, string>,
): DisplayFormValues {
    const butlerEnabled = experimentalConfig?.get("butler_experiment_enabled") === "true";
    const savedHomeWindow = experimentalConfig?.get("default_home_window") || "ask";
    const defaultHomeWindow =
        savedHomeWindow === "butler_experiment" && !butlerEnabled
            ? "ask"
            : savedHomeWindow;

    return {
        default_home_window: defaultHomeWindow,
        theme: displayConfig?.get("theme") || "default",
        color_mode: displayConfig?.get("color_mode") || "system",
        user_message_markdown_render:
            displayConfig?.get("user_message_markdown_render") || "disabled",
        notification_on_butler_reply: displayConfig?.get("notification_on_butler_reply") !== "false",
        notification_on_completion:
            displayConfig?.get("notification_on_completion") === "true",
        // 等待审批的提醒默认开启，只有显式关闭才不发。
        notification_on_permission:
            displayConfig?.get("notification_on_permission") !== "false",
        mobile_haptics_enabled:
            displayConfig?.get("mobile_haptics_enabled") !== "false",
        code_theme_light: displayConfig?.get("code_theme_light") || "github",
        code_theme_dark: displayConfig?.get("code_theme_dark") || "github-dark",
        merge_assistant_messages:
            displayConfig?.get("merge_assistant_messages") !== "disabled",
        show_thinking: displayConfig?.get("show_thinking") !== "disabled",
        preview_code_show_toolbar:
            displayConfig?.get("preview_code_show_toolbar") === "enabled",
        mcp_tool_call_component_id:
            displayConfig?.get("mcp_tool_call_component_id") || "auto",
    };
}

export function serializeDisplayFormValues(values: DisplayFormValues) {
    return {
        theme: values.theme,
        color_mode: values.color_mode,
        user_message_markdown_render: values.user_message_markdown_render,
        notification_on_butler_reply: values.notification_on_butler_reply.toString(),
        notification_on_completion: values.notification_on_completion.toString(),
        notification_on_permission: values.notification_on_permission.toString(),
        mobile_haptics_enabled: values.mobile_haptics_enabled.toString(),
        code_theme_light: values.code_theme_light,
        code_theme_dark: values.code_theme_dark,
        merge_assistant_messages: values.merge_assistant_messages
            ? "enabled"
            : "disabled",
        show_thinking: values.show_thinking ? "enabled" : "disabled",
        preview_code_show_toolbar: values.preview_code_show_toolbar
            ? "enabled"
            : "disabled",
        mcp_tool_call_component_id: values.mcp_tool_call_component_id || "auto",
    };
}
