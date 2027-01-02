use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReadUnit {
    Line,
    Char,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ReadFileRequest {
    pub file_path: String,
    pub offset: Option<i64>,
    pub limit: Option<usize>,
    pub unit: Option<ReadUnit>,
    pub query: Option<String>,
}

impl ReadFileRequest {
    /// 行和字符都从 1 起算，负数从末尾定位。兼容旧调用的 0。
    pub(crate) fn start_index(&self, total: usize) -> usize {
        let offset = self.offset.unwrap_or(1);
        if offset < 0 {
            let distance = usize::try_from(offset.unsigned_abs()).unwrap_or(usize::MAX);
            total.saturating_sub(distance)
        } else {
            usize::try_from(offset).unwrap_or(usize::MAX).saturating_sub(1)
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.limit == Some(0) {
            return Err("limit 必须大于 0".into());
        }
        if let Some(query) = &self.query {
            if query.is_empty() || query.contains('\n') || query.chars().count() > TEXT_PAGE_SIZE {
                return Err(format!("query 需要 1 到 {TEXT_PAGE_SIZE} 个字符的单行关键词"));
            }
        }
        Ok(())
    }
}

pub(crate) const TEXT_PAGE_SIZE: usize = 4000;

/// 文件读取响应
pub enum ReadFileResponse {
    Text {
        file_path: String,
        content: String,
        start_line: usize,
        end_line: usize,
        total_lines: usize,
        next: Option<(ReadUnit, usize)>,
        matched: Option<bool>,
    },
    Image(crate::utils::prompt_image::PromptImage),
}

impl ReadFileResponse {
    pub fn into_tool_result(self) -> serde_json::Value {
        use serde_json::json;
        match self {
            Self::Text { file_path, content, start_line, end_line, total_lines, next, matched } => {
                // 部分模型通道只转发 text，续读位置也要对模型可见。
                let mut text = content;
                if matched == Some(false) {
                    text = format!("从指定位置起未找到匹配，共 {total_lines} 行。");
                } else if let Some((unit, offset)) = next {
                    let name = if unit == ReadUnit::Char { "char" } else { "line" };
                    text.push_str(&format!("\n[续读用 unit=\"{name}\", offset={offset}]"));
                }
                json!({
                    "content": [{"type": "text", "text": text}],
                    "isError": false,
                    "metadata": {
                        "file_path": file_path, "start_line": start_line, "end_line": end_line,
                        "total_lines": total_lines, "has_more": next.is_some(),
                        "next_unit": next.map(|n| n.0), "next_offset": next.map(|n| n.1),
                        "matched": matched
                    }
                })
            }
            Self::Image(image) => {
                let mut summary = format!(
                    "已读取图片，原图 {}×{}，附图 {}。",
                    image.source_width, image.source_height, image.mime
                );
                if image.reencoded {
                    summary.push_str(&format!("已转换为 {}×{}，源文件未修改。", image.width, image.height));
                }
                json!({
                    "content": [
                        {"type": "text", "text": summary},
                        {"type": "image", "mimeType": image.mime, "data": image.base64}
                    ],
                    "isError": false
                })
            }
        }
    }
}

/// 文件写入请求
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WriteFileRequest {
    /// 文件的绝对路径
    pub file_path: String,
    /// 要写入的完整内容
    pub content: String,
}

/// 文件写入响应
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WriteFileResponse {
    /// 文件路径
    pub file_path: String,
    /// 写入的字节数
    pub bytes_written: usize,
    /// 成功消息
    pub message: String,
}

/// 文件编辑请求
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EditFileRequest {
    /// 文件的绝对路径
    pub file_path: String,
    /// 要查找替换的旧文本
    pub old_string: String,
    /// 替换后的新文本
    pub new_string: String,
    /// 是否替换所有匹配项（默认false，只替换第一个）
    pub replace_all: Option<bool>,
}

/// 文件编辑响应
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EditFileResponse {
    /// 文件路径
    pub file_path: String,
    /// 替换的次数
    pub replacements_made: usize,
    /// 成功消息
    pub message: String,
}

/// 目录列表请求
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ListDirectoryRequest {
    /// 目录路径
    pub path: String,
    /// 可选的 glob 模式过滤
    pub pattern: Option<String>,
    /// 是否递归列出子目录
    pub recursive: Option<bool>,
}

/// 目录项
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DirectoryEntry {
    /// 文件/目录名
    pub name: String,
    /// 完整路径
    pub path: String,
    /// 是否为目录
    pub is_directory: bool,
    /// 文件大小（字节），目录为 None
    pub size: Option<u64>,
    /// 修改时间（Unix 时间戳）
    pub modified: Option<u64>,
}

/// 目录列表响应
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ListDirectoryResponse {
    /// 目录路径
    pub path: String,
    /// 目录项列表
    pub entries: Vec<DirectoryEntry>,
    /// 总数量
    pub total_count: usize,
}

/// Bash 执行请求
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecuteBashRequest {
    /// 要执行的命令
    pub command: String,
    /// 命令描述（可选）
    pub description: Option<String>,
    /// 超时时间（毫秒，可选，默认 60000）
    pub timeout: Option<u64>,
    /// 是否后台运行（可选，默认 false）
    pub run_in_background: Option<bool>,
}

/// Bash 执行响应
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecuteBashResponse {
    /// 如果是后台运行，返回 bash_id
    pub bash_id: Option<String>,
    /// 命令输出（非后台运行时返回）
    pub output: Option<String>,
    /// 退出码（非后台运行时返回）
    pub exit_code: Option<i32>,
    /// 状态消息
    pub message: String,
}

/// 获取 Bash 输出请求
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GetBashOutputRequest {
    /// Bash 任务 ID
    pub bash_id: String,
    /// 可选的正则过滤器
    pub filter: Option<String>,
}

/// Bash 进程状态
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum BashProcessStatus {
    /// 运行中
    Running,
    /// 已完成
    Completed,
    /// 出错
    Error,
}

/// 获取 Bash 输出响应
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GetBashOutputResponse {
    /// Bash 任务 ID
    pub bash_id: String,
    /// 进程状态
    pub status: BashProcessStatus,
    /// 新增输出内容（自上次读取后）
    pub output: String,
    /// 退出码（如果已完成）
    pub exit_code: Option<i32>,
}

/// 权限请求事件
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PermissionRequestEvent {
    /// 请求 ID
    pub request_id: String,
    /// 操作类型
    pub operation: String,
    /// 请求的路径
    pub path: String,
    /// 会话 ID（用于关联到特定的会话/窗口）
    pub conversation_id: Option<i64>,
}

/// 权限决策
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum PermissionDecision {
    /// 仅本次允许
    Allow,
    /// 单次对话信任（当前对话期间该路径自动放行）
    AllowForConversation,
    /// 添加到助手信任列表（持久化到助手配置，该助手的对话自动放行）
    AllowForAssistant,
    /// 允许并加入白名单
    AllowAndSave,
    /// 拒绝
    Deny,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_permission_decision_serialize() {
        let allow = PermissionDecision::Allow;
        let json = serde_json::to_string(&allow).unwrap();
        assert_eq!(json, "\"allow\"");

        let allow_conversation = PermissionDecision::AllowForConversation;
        let json = serde_json::to_string(&allow_conversation).unwrap();
        assert_eq!(json, "\"allow_for_conversation\"");

        let allow_assistant = PermissionDecision::AllowForAssistant;
        let json = serde_json::to_string(&allow_assistant).unwrap();
        assert_eq!(json, "\"allow_for_assistant\"");

        let allow_save = PermissionDecision::AllowAndSave;
        let json = serde_json::to_string(&allow_save).unwrap();
        assert_eq!(json, "\"allow_and_save\"");

        let deny = PermissionDecision::Deny;
        let json = serde_json::to_string(&deny).unwrap();
        assert_eq!(json, "\"deny\"");
    }

    #[test]
    fn test_permission_decision_deserialize() {
        let allow: PermissionDecision = serde_json::from_str("\"allow\"").unwrap();
        assert_eq!(allow, PermissionDecision::Allow);

        let allow_conversation: PermissionDecision =
            serde_json::from_str("\"allow_for_conversation\"").unwrap();
        assert_eq!(allow_conversation, PermissionDecision::AllowForConversation);

        let allow_assistant: PermissionDecision =
            serde_json::from_str("\"allow_for_assistant\"").unwrap();
        assert_eq!(allow_assistant, PermissionDecision::AllowForAssistant);

        let allow_save: PermissionDecision = serde_json::from_str("\"allow_and_save\"").unwrap();
        assert_eq!(allow_save, PermissionDecision::AllowAndSave);
    }

    #[test]
    fn test_bash_process_status_serialize() {
        let running = BashProcessStatus::Running;
        let json = serde_json::to_string(&running).unwrap();
        assert_eq!(json, "\"running\"");
    }
}
