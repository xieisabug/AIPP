use super::convert_markdown_to_docx;
use crate::db::conversation_db::AttachmentType;
use std::io::Cursor;

#[test]
fn test_docx_zip_roundtrip_preserves_headings_and_table_text() {
    let bytes = convert_markdown_to_docx("# 标题\n\n| 列名 |\n| --- |\n| 单元格 |").unwrap();
    let text = crate::api::attachment_api::extract_office_text(Cursor::new(bytes), AttachmentType::Word)
        .unwrap();
    assert!(text.contains("标题"));
    assert!(text.contains("单元格"));
}
