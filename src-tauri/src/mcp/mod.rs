// Central MCP module: prompt building, detection, execution API, and builtin wrappers

pub mod builtin_mcp;
pub mod apps;
pub mod butler_tools;
pub(crate) mod assistant_access;
pub mod detection;
pub(crate) mod dsml;
pub mod execution_api;
pub(crate) mod http_transport;
mod content_redaction;
#[cfg(test)]
mod content_redaction_tests;
#[cfg(test)]
mod http_transport_tests;
#[cfg(test)]
mod http_transport_auth_tests;
pub(crate) mod tool_result;
pub mod tool_review;
pub(crate) mod chat_review;
pub(crate) mod tool_grants;
pub mod tool_review_output;
pub mod prompt;
pub mod registry_api;
pub(crate) mod schema_view;
pub(crate) mod stdio_args;
pub mod summarizer;
pub mod util;

// Re-exports for convenience to minimize callsite churn
pub use detection::detect_and_process_mcp_calls;
pub use prompt::{
    collect_mcp_info_for_assistant, format_mcp_prompt,
    is_dynamic_mcp_loading_enabled_for_assistant, MCPInfoForAssistant,
};

pub use butler_tools::collect_mcp_info_for_conversation;
