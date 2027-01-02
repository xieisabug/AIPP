use super::types::{ReadFileRequest, ReadFileResponse, ReadUnit, TEXT_PAGE_SIZE};
use std::io::{BufRead, Seek};

/// 只缓存当前行和本页。负数定位才需要预先统计长度。
pub(crate) fn read_page(
    mut reader: impl BufRead + Seek,
    request: &ReadFileRequest,
) -> Result<ReadFileResponse, String> {
    request.validate()?;
    let chars = request.unit == Some(ReadUnit::Char);
    let mut line = String::new();
    let mut total = 0;
    if request.offset.is_some_and(|offset| offset < 0) {
        if chars {
            while read_line(&mut reader, &mut line)? {
                total += line.chars().count();
            }
        } else {
            while reader.skip_until(b'\n').map_err(|e| e.to_string())? > 0 {
                total += 1;
            }
        }
        reader.rewind().map_err(|e| e.to_string())?;
    }
    let skip = request.start_index(total);
    let mut lines_left = if chars { usize::MAX } else { request.limit.unwrap_or(2000) };
    let mut remaining = if chars {
        request.limit.unwrap_or(TEXT_PAGE_SIZE).min(TEXT_PAGE_SIZE)
    } else {
        TEXT_PAGE_SIZE
    };
    let mut content = String::new();
    let mut start_line = 0;
    let mut end_line = 0;
    let mut total_lines = 0;
    let mut consumed = 0;
    let mut next = None;
    while read_line(&mut reader, &mut line)? {
        total_lines += 1;
        if remaining == 0 || lines_left == 0 {
            if next.is_none() {
                next = Some(if chars {
                    (ReadUnit::Char, consumed + 1)
                } else {
                    (ReadUnit::Line, total_lines)
                });
            }
            continue;
        }
        let before = consumed;
        consumed += line.chars().count();
        let mut part = line.as_str();
        if start_line == 0 {
            if chars {
                if consumed <= skip {
                    continue;
                }
                let shift = skip.saturating_sub(before);
                if shift > 0 {
                    part = &line[line.char_indices().nth(shift).unwrap().0..];
                }
            } else if total_lines <= skip {
                continue;
            }
            if let Some(query) = request.query.as_deref() {
                let Some(hit) = part.find(query) else { continue };
                // 按行时保留命中行的开头，超长前缀不能挤掉关键词。
                if chars || part[..hit + query.len()].chars().count() > remaining {
                    part = &part[hit..];
                }
            }
            start_line = total_lines;
        }
        end_line = total_lines;
        lines_left -= 1;
        if let Some((cut, _)) = part.char_indices().nth(remaining) {
            content.push_str(&part[..cut]);
            next = Some((ReadUnit::Char, consumed - part[cut..].chars().count() + 1));
            remaining = 0;
        } else {
            content.push_str(part);
            remaining -= part.chars().count();
        }
    }
    let matched = request.query.as_ref().map(|_| start_line != 0);
    if start_line == 0 {
        start_line = total_lines + 1;
        end_line = total_lines;
    }
    Ok(ReadFileResponse::Text {
        file_path: request.file_path.clone(), content, start_line, end_line, total_lines, next, matched,
    })
}

fn read_line(reader: &mut impl BufRead, line: &mut String) -> Result<bool, String> {
    line.clear();
    reader.read_line(line).map(|n| n != 0).map_err(|e| format!("读取 UTF-8 文本失败：{e}"))
}
