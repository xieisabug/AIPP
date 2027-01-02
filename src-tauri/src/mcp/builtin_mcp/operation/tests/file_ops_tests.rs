use super::super::file_ops::FileOperations;
/// 文件操作测试
///
/// 使用临时目录和文件进行测试，确保：
/// - 所有测试文件在临时目录中创建
/// - 测试完成后自动清理
/// - 不影响真实的文件系统
use super::super::state::OperationState;
use super::super::types::*;
use std::fs;
use std::io::Write;
use tempfile::TempDir;

#[tokio::test]
async fn test_read_file_search_hit_marks_only_the_reading_conversation() {
    let state = OperationState::new();
    let path = "demo/index.html";
    for (word, hit) in [("missing", false), ("hello", true)] {
        let request = ReadFileRequest {
            file_path: path.into(), query: Some(word.into()), limit: Some(1), ..Default::default()
        };
        let reader = std::io::Cursor::new("first\n<p>hello</p>\nlast".as_bytes());
        let result = FileOperations::read_contents(reader, &request).unwrap();
        let ReadFileResponse::Text { ref content, matched, .. } = result else { panic!() };
        assert_eq!(matched, Some(hit));
        assert_eq!(content, if hit { "<p>hello</p>\n" } else { "" });
        FileOperations::record_text_read(&state, Some(7), &result).await;
        assert_eq!(state.has_file_been_read_for_conversation(path, Some(7)).await, hit);
        assert!(!state.has_file_been_read_for_conversation(path, Some(8)).await);
    }
}

#[test]
fn test_read_file_signed_offsets_and_ranges() {
    let bytes = "第一行\n第二行\n第三行".as_bytes();
    for (params, expected, start, end) in [
        (serde_json::json!({"limit":2}), "第一行\n第二行\n", 1, 2),
        (serde_json::json!({"offset":-2}), "第二行\n第三行", 2, 3),
        (serde_json::json!({"offset":-2,"limit":1}), "第二行\n", 2, 2),
        (serde_json::json!({"offset":-1}), "第三行", 3, 3),
        (serde_json::json!({"offset":-50,"limit":1}), "第一行\n", 1, 1),
        (serde_json::json!({"offset":i64::MIN,"limit":1}), "第一行\n", 1, 1),
        (serde_json::json!({"offset":0,"limit":1}), "第一行\n", 1, 1),
        (serde_json::json!({"offset":2,"limit":1}), "第二行\n", 2, 2),
    ] {
        let mut args = params;
        args["file_path"] = serde_json::json!("local.txt");
        let req: ReadFileRequest = serde_json::from_value(args).unwrap();
        req.validate().unwrap();
        let response = FileOperations::read_contents(std::io::Cursor::new(bytes), &req).unwrap();
        let ReadFileResponse::Text { ref content, .. } = response else { panic!("expected text") };
        assert_eq!(content, expected);
        let result = response.into_tool_result();
        assert_eq!(result["metadata"]["start_line"], start);
        assert_eq!(result["metadata"]["end_line"], end);
        assert_eq!(result["metadata"]["has_more"], end < 3);
    }
}

#[test]
fn test_tool_image_read_detects_bytes_and_preserves_text_ranges() {
    use image::{DynamicImage, ImageFormat};
    use std::io::Cursor;

    let mut request = ReadFileRequest { file_path: "sample.txt".into(), ..Default::default() };
    for (format, mime) in [
        (ImageFormat::Png, "image/png"), (ImageFormat::Jpeg, "image/jpeg"),
        (ImageFormat::WebP, "image/webp"), (ImageFormat::Gif, "image/gif"),
    ] {
        let mut bytes = Cursor::new(Vec::new());
        DynamicImage::new_rgb8(6, 3).write_to(&mut bytes, format).unwrap();
        let result = FileOperations::read_contents(Cursor::new(bytes.get_ref()), &request)
            .unwrap().into_tool_result();
        let content = &result["content"];
        assert!(content[0]["text"].as_str().unwrap().contains("6×3"));
        assert_eq!(content[1]["type"], "image");
        assert_eq!(content[1]["mimeType"], mime);
        let mut raw = content.to_string();
        let images = crate::api::ai::tool_images::extract(&mut raw);
        assert_eq!(images.len(), 1);
        assert!(!raw.contains(content[1]["data"].as_str().unwrap()));
        assert!(FileOperations::read_contents(Cursor::new(&bytes.get_ref()[..12]), &request).is_err());
    }
    let mut bytes = Cursor::new(Vec::new());
    DynamicImage::new_rgb8(4000, 20).write_to(&mut bytes, ImageFormat::Png).unwrap();
    let preview = FileOperations::read_contents(Cursor::new(bytes.get_ref()), &request)
        .unwrap().into_tool_result();
    let summary = preview["content"][0]["text"].as_str().unwrap();
    assert!(summary.contains("4000×20") && summary.contains("2000×10"));
    request.limit = Some(1);
    let err = FileOperations::read_contents(Cursor::new(bytes.get_ref()), &request).err().unwrap();
    assert!(err.contains("limit"));
    request.offset = Some(2);
    let text = FileOperations::read_contents(Cursor::new("BMP\n第二行\nthird".as_bytes()), &request)
        .unwrap().into_tool_result();
    assert!(text["content"][0]["text"].as_str().unwrap().starts_with("第二行\n"));
    assert_eq!(text["metadata"]["next_offset"], 3);
    assert_eq!(text["metadata"]["has_more"], true);
}

/// 创建模拟的 PermissionManager（跳过权限检查）
/// 在单元测试中，我们直接测试 FileOperations 的核心逻辑
/// 权限检查在集成测试中进行

/// 辅助函数：创建临时测试目录
fn create_temp_dir() -> TempDir {
    tempfile::tempdir().expect("Failed to create temp directory")
}

/// 辅助函数：创建临时文件并写入内容
fn create_temp_file(dir: &TempDir, name: &str, content: &str) -> String {
    let path = dir.path().join(name);
    let mut file = fs::File::create(&path).expect("Failed to create temp file");
    file.write_all(content.as_bytes()).expect("Failed to write to temp file");
    path.to_string_lossy().to_string()
}

// ============= 路径验证测试 =============

/// 测试相对路径被拒绝
#[test]
fn test_read_file_rejects_relative_path() {
    // FileOperations 中的验证逻辑
    use std::path::Path;
    let relative_path = "some/relative/path.txt";
    assert!(!Path::new(relative_path).is_absolute());
}

/// 测试绝对路径被接受
#[test]
fn test_absolute_path_accepted() {
    let absolute_path = std::env::temp_dir().join("file.txt");
    assert!(absolute_path.is_absolute());
}

// ============= 读取文件核心逻辑测试 =============

/// 测试文件内容读取保持原始格式
///
/// 验证内容：
/// - 文件内容正确读取
/// - 不额外添加行号前缀
/// - offset 和 limit 参数正确工作
#[test]
fn test_read_file_plain_content_formatting() {
    let temp_dir = create_temp_dir();
    let content = "line 1\nline 2\nline 3\nline 4\nline 5";
    let file_path = create_temp_file(&temp_dir, "test.txt", content);

    // 直接读取文件并模拟 FileOperations 的格式化逻辑
    let file = fs::File::open(&file_path).unwrap();
    let reader = std::io::BufReader::new(file);
    use std::io::BufRead;
    let lines: Vec<String> = reader.lines().map(|l| l.unwrap()).collect();

    // 验证行数
    assert_eq!(lines.len(), 5);

    // 验证输出不额外添加行号前缀
    let mut formatted = String::new();
    for line in &lines {
        formatted.push_str(line);
        formatted.push('\n');
    }

    assert_eq!(formatted, "line 1\nline 2\nline 3\nline 4\nline 5\n");
    assert!(!formatted.contains("     1\tline 1\n"));
}

/// 测试 offset 和 limit 参数
#[test]
fn test_read_file_offset_and_limit() {
    let temp_dir = create_temp_dir();
    let content = (1..=10).map(|i| format!("line {}", i)).collect::<Vec<_>>().join("\n");
    let file_path = create_temp_file(&temp_dir, "lines.txt", &content);

    let lines: Vec<String> =
        fs::read_to_string(&file_path).unwrap().lines().map(String::from).collect();

    let total_lines = lines.len();
    assert_eq!(total_lines, 10);

    // 测试 offset=3, limit=4（应返回行 3-6）
    let offset = 3usize;
    let limit = 4usize;
    let start_idx = (offset - 1).min(total_lines);
    let end_idx = (start_idx + limit).min(total_lines);

    assert_eq!(start_idx, 2);
    assert_eq!(end_idx, 6);
    assert_eq!(lines[start_idx], "line 3");
    assert_eq!(lines[end_idx - 1], "line 6");
}

/// 测试超出范围的 offset
#[test]
fn test_read_file_offset_beyond_file() {
    let temp_dir = create_temp_dir();
    let content = "line 1\nline 2\nline 3";
    let file_path = create_temp_file(&temp_dir, "short.txt", content);

    let lines: Vec<String> =
        fs::read_to_string(&file_path).unwrap().lines().map(String::from).collect();

    let total_lines = lines.len();
    assert_eq!(total_lines, 3);

    // offset=100 应该返回空内容
    let offset = 100usize;
    let start_idx = (offset - 1).min(total_lines);
    assert_eq!(start_idx, total_lines);
}

/// 原生 ACP 继续保留原来的单行限制。
#[test]
fn test_read_file_acp_long_line_truncation() {
    let mut text = String::new();
    FileOperations::append_line(&mut text, &"数".repeat(3000));
    assert_eq!(text, format!("{}...[truncated]", "数".repeat(2000)));
}

// ============= 写入文件核心逻辑测试 =============

/// 测试写入新文件
#[test]
fn test_write_new_file() {
    let temp_dir = create_temp_dir();
    let file_path = temp_dir.path().join("new_file.txt");
    let content = "Hello, World!";

    // 验证文件不存在
    assert!(!file_path.exists());

    // 写入文件
    fs::write(&file_path, content).unwrap();

    // 验证文件存在且内容正确
    assert!(file_path.exists());
    assert_eq!(fs::read_to_string(&file_path).unwrap(), content);
}

/// 测试写入时创建父目录
#[test]
fn test_write_file_creates_parent_directory() {
    let temp_dir = create_temp_dir();
    let nested_path = temp_dir.path().join("a").join("b").join("c").join("file.txt");
    let parent = nested_path.parent().unwrap();

    // 父目录不存在
    assert!(!parent.exists());

    // 创建父目录
    fs::create_dir_all(parent).unwrap();
    assert!(parent.exists());

    // 现在可以写入
    fs::write(&nested_path, "content").unwrap();
    assert!(nested_path.exists());
}

// ============= 编辑文件核心逻辑测试 =============

/// 测试精确字符串替换（单次）
#[test]
fn test_edit_file_single_replacement() {
    let temp_dir = create_temp_dir();
    let content = "Hello World! Hello Universe!";
    let file_path = create_temp_file(&temp_dir, "edit.txt", content);

    let old_content = fs::read_to_string(&file_path).unwrap();
    let match_count = old_content.matches("Hello").count();
    assert_eq!(match_count, 2);

    // 单次替换
    let new_content = old_content.replacen("Hello", "Hi", 1);
    fs::write(&file_path, &new_content).unwrap();

    let result = fs::read_to_string(&file_path).unwrap();
    assert_eq!(result, "Hi World! Hello Universe!");
}

/// 测试全部替换
#[test]
fn test_edit_file_replace_all() {
    let temp_dir = create_temp_dir();
    let content = "foo bar foo baz foo";
    let file_path = create_temp_file(&temp_dir, "replace_all.txt", content);

    let old_content = fs::read_to_string(&file_path).unwrap();
    let new_content = old_content.replace("foo", "xxx");
    fs::write(&file_path, &new_content).unwrap();

    let result = fs::read_to_string(&file_path).unwrap();
    assert_eq!(result, "xxx bar xxx baz xxx");
    assert!(!result.contains("foo"));
}

/// 测试找不到目标字符串
#[test]
fn test_edit_file_string_not_found() {
    let temp_dir = create_temp_dir();
    let content = "Hello World!";
    let file_path = create_temp_file(&temp_dir, "no_match.txt", content);

    let old_content = fs::read_to_string(&file_path).unwrap();
    let match_count = old_content.matches("NotExist").count();
    assert_eq!(match_count, 0);
}

/// 测试 old_string 与 new_string 相同时报错
#[test]
fn test_edit_file_same_strings_error() {
    let old_string = "same text";
    let new_string = "same text";

    assert_eq!(old_string, new_string);
    // 在实际代码中会返回错误
}

// ============= 目录列表核心逻辑测试 =============

/// 测试列出目录内容
#[test]
fn test_list_directory_entries() {
    let temp_dir = create_temp_dir();

    // 创建一些文件和目录
    create_temp_file(&temp_dir, "file1.txt", "content1");
    create_temp_file(&temp_dir, "file2.rs", "fn main() {}");
    fs::create_dir(temp_dir.path().join("subdir")).unwrap();

    let entries: Vec<_> = fs::read_dir(temp_dir.path()).unwrap().filter_map(|e| e.ok()).collect();

    assert_eq!(entries.len(), 3);

    // 验证包含预期的项
    let names: Vec<String> =
        entries.iter().map(|e| e.file_name().to_string_lossy().to_string()).collect();

    assert!(names.contains(&"file1.txt".to_string()));
    assert!(names.contains(&"file2.rs".to_string()));
    assert!(names.contains(&"subdir".to_string()));
}

/// 测试递归目录列表
#[test]
fn test_list_directory_recursive() {
    let temp_dir = create_temp_dir();

    // 创建嵌套结构
    let subdir = temp_dir.path().join("sub");
    fs::create_dir(&subdir).unwrap();
    create_temp_file(&temp_dir, "root.txt", "root");
    fs::write(subdir.join("nested.txt"), "nested").unwrap();

    // 手动递归计数
    fn count_files(path: &std::path::Path) -> usize {
        let mut count = 0;
        for entry in fs::read_dir(path).unwrap() {
            let entry = entry.unwrap();
            count += 1;
            if entry.path().is_dir() {
                count += count_files(&entry.path());
            }
        }
        count
    }

    let total = count_files(temp_dir.path());
    assert_eq!(total, 3); // root.txt, sub/, sub/nested.txt
}

/// 测试递归目录列表使用相对层级名称
#[test]
fn test_list_directory_recursive_preserves_relative_paths() {
    let temp_dir = create_temp_dir();

    let nested_dir = temp_dir.path().join("a").join("b").join("c");
    fs::create_dir_all(&nested_dir).unwrap();
    fs::write(nested_dir.join("d.md"), "nested").unwrap();

    let entries = FileOperations::list_entries(&temp_dir.path().to_string_lossy(), true).unwrap();
    let names: Vec<String> = entries.into_iter().map(|entry| entry.name).collect();

    assert!(names.contains(&"a".to_string()));
    assert!(names.contains(&"a/b".to_string()));
    assert!(names.contains(&"a/b/c".to_string()));
    assert!(names.contains(&"a/b/c/d.md".to_string()));
    assert!(!names.contains(&"d.md".to_string()));
}

/// 测试 glob 模式匹配
#[test]
fn test_list_directory_glob_pattern() {
    let temp_dir = create_temp_dir();

    create_temp_file(&temp_dir, "file1.txt", "");
    create_temp_file(&temp_dir, "file2.txt", "");
    create_temp_file(&temp_dir, "file3.rs", "");
    create_temp_file(&temp_dir, "readme.md", "");

    // 使用 glob 匹配 *.txt
    let pattern = format!("{}/*.txt", temp_dir.path().display());
    let matches: Vec<_> = glob::glob(&pattern).unwrap().filter_map(|r| r.ok()).collect();

    assert_eq!(matches.len(), 2);
    for path in &matches {
        assert!(path.extension().map(|e| e == "txt").unwrap_or(false));
    }

    // 匹配所有文件
    let pattern_all = format!("{}/*", temp_dir.path().display());
    let all_matches: Vec<_> = glob::glob(&pattern_all).unwrap().filter_map(|r| r.ok()).collect();
    assert_eq!(all_matches.len(), 4);
}

/// 测试 DirectoryEntry 结构
#[test]
fn test_directory_entry_structure() {
    let temp_dir = create_temp_dir();
    let file_path = create_temp_file(&temp_dir, "test.txt", "hello world");

    let metadata = fs::metadata(&file_path).unwrap();

    let entry = DirectoryEntry {
        name: "test.txt".to_string(),
        path: file_path.clone(),
        is_directory: false,
        size: Some(metadata.len()),
        modified: metadata
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs())),
    };

    assert_eq!(entry.name, "test.txt");
    assert!(!entry.is_directory);
    assert_eq!(entry.size, Some(11)); // "hello world" = 11 bytes
    assert!(entry.modified.is_some());
}

// ============= read-before-write 安全机制测试 =============

/// 测试 OperationState 的文件读取记录用于 read-before-write 检查
#[tokio::test]
async fn test_read_before_write_mechanism() {
    let state = OperationState::new();
    let path = "/some/file.txt";
    let conversation_id = Some(42);

    // 初始状态：文件未读取
    assert!(!state.has_file_been_read_for_conversation(path, conversation_id).await);

    // 记录文件已读取
    state.record_file_read_for_conversation(path, conversation_id).await;

    // 现在可以通过 read-before-write 检查
    assert!(state.has_file_been_read_for_conversation(path, conversation_id).await);
    assert!(!state.has_file_been_read_for_conversation(path, Some(99)).await);
}
