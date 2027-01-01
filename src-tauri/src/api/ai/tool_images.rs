//! Keep MCP images out of tool text and attach the bytes read at execution time.
//! Never resolve a path or URL supplied by an MCP server when replaying a result.
use crate::db::conversation_db::{AttachmentType, MessageAttachment};
use serde_json::Value;

#[cfg(test)]
#[path = "tool_images_tests.rs"]
mod tests;

pub(crate) fn extract(content: &mut String) -> Vec<MessageAttachment> {
    let start = content.strip_prefix("Tool execution completed:")
        .and_then(|_| content.find("\nResult:\n"))
        .map_or(0, |index| index + "\nResult:\n".len());
    let raw = content[start..].trim();
    if !raw.starts_with('[') || !raw.contains("\"image\"") {
        return Vec::new();
    }
    let Ok(mut blocks) = serde_json::from_str::<Vec<Value>>(raw) else {
        return Vec::new();
    };
    let mut images = Vec::new();
    let mut changed = false;
    blocks.retain_mut(|block| {
        if block["type"] != "image" {
            return true;
        }
        changed = true;
        let mime = block["mimeType"].as_str().unwrap_or_default();
        let data = block["data"].as_str().unwrap_or_default();
        if !matches!(mime, "image/png" | "image/jpeg" | "image/webp" | "image/gif")
            || data.is_empty() || data.len() > crate::utils::prompt_image::MAX_BASE64_BYTES
        {
            *block = serde_json::json!({"type":"text","text":"图片数据缺失、格式不支持或超过单图大小限制。"});
            return true;
        }
        let url = format!("data:{mime};base64,{data}");
        let Ok(image) = crate::utils::prompt_image::prepare_data_url(&url) else {
            *block = serde_json::json!({"type":"text","text":"工具返回了无法解析的图片。"});
            return true;
        };
        // Budget estimate only. Count 32px tiles rather than characters in the base64 transport.
        let tiles = image.width.div_ceil(32) * image.height.div_ceil(32);
        images.push(MessageAttachment {
            id: 0,
            message_id: 0,
            attachment_type: AttachmentType::Image,
            attachment_url: None,
            attachment_content: Some(image.data_url()),
            attachment_hash: None,
            use_vector: false,
            token_count: Some((tiles + 85) as i32),
        });
        false
    });
    if changed {
        if blocks.is_empty() {
            blocks.push(serde_json::json!({"type":"text","text":format!("返回了 {} 张图片。", images.len())}));
        }
        content.truncate(start);
        content.push_str(&Value::Array(blocks).to_string());
    }
    images
}
