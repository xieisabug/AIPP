//! Tokenized search, relevance ranking, and compact catalog formatting for dynamic MCP loading.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

pub(crate) const MAX_FUZZY_LOADED_TOOLS: usize = 8;
pub(crate) const MAX_MORE_CANDIDATES: usize = 12;
pub(crate) const MAX_KEYWORD_SERVER_RESULTS: usize = 12;
pub(crate) const CATALOG_TOOL_PREVIEW_LIMIT: usize = 10;

#[derive(Debug, Clone)]
pub(crate) struct ServerToolSnippet {
    pub tool_name: String,
    pub summary: String,
    pub raw_description: String,
    pub param_names: Vec<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct ServerSearchCandidate {
    pub server_name: String,
    pub summary: String,
    pub tools: Vec<ServerToolSnippet>,
}

#[derive(Debug, Clone)]
pub(crate) struct ToolSearchCandidate {
    pub server_name: String,
    pub tool_name: String,
    pub summary: String,
    pub raw_description: String,
    pub param_names: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ToolSelectionResult {
    pub selected_indices: Vec<usize>,
    pub truncated: bool,
    pub more_candidates: Vec<(String, String)>,
}

pub(crate) fn is_list_all_query(keyword: &str) -> bool {
    let trimmed = keyword.trim().to_lowercase();
    trimmed.is_empty()
        || matches!(
            trimmed.as_str(),
            "*" | "all" | "list" | "all_servers" | "全部" | "所有" | "全部工具" | "全部工具集"
        )
}

pub(crate) fn parse_tool_selector(selector: &str) -> (Option<String>, String) {
    let trimmed = selector.trim();
    if let Some((server_name, tool_name)) = trimmed.split_once("::") {
        let server_name = server_name.trim();
        let tool_name = tool_name.trim();
        if !server_name.is_empty() && !tool_name.is_empty() {
            return (Some(server_name.to_lowercase()), tool_name.to_string());
        }
    }
    (None, trimmed.to_string())
}

pub(crate) fn normalize_identifier(text: &str) -> String {
    text.chars()
        .filter(|ch| ch.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn is_cjk(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0x3040..=0x30FF
            | 0xAC00..=0xD7AF
    )
}

fn is_query_stopword(token: &str) -> bool {
    matches!(
        token,
        "a" | "an"
            | "the"
            | "to"
            | "for"
            | "of"
            | "and"
            | "or"
            | "in"
            | "on"
            | "with"
            | "by"
            | "from"
            | "mcp"
            | "tool"
            | "tools"
            | "server"
            | "toolset"
            | "工具"
            | "工具集"
            | "服务"
            | "使用"
            | "调用"
    )
}

fn push_unique(tokens: &mut Vec<String>, seen: &mut HashSet<String>, token: String) {
    if !token.is_empty() && seen.insert(token.clone()) {
        tokens.push(token);
    }
}

/// Split ASCII identifiers (including camelCase / snake_case / kebab-case) and CJK runs.
/// When `expand_cjk_bigrams` is true, contiguous CJK sequences of length >= 3 also emit
/// overlapping 2-char bigrams so multi-concept Chinese phrases still match summaries.
pub(crate) fn tokenize(text: &str, expand_cjk_bigrams: bool) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut seen = HashSet::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        let ch = chars[i];
        if ch.is_ascii_alphanumeric() {
            let start = i;
            i += 1;
            while i < chars.len() && chars[i].is_ascii_alphanumeric() {
                let prev = chars[i - 1];
                let curr = chars[i];
                let next_is_lower = chars.get(i + 1).is_some_and(|c| c.is_ascii_lowercase());
                let split_camel = (prev.is_ascii_lowercase() && curr.is_ascii_uppercase())
                    || (prev.is_ascii_uppercase() && curr.is_ascii_uppercase() && next_is_lower)
                    || (prev.is_ascii_alphabetic() && curr.is_ascii_digit())
                    || (prev.is_ascii_digit() && curr.is_ascii_alphabetic());
                if split_camel {
                    break;
                }
                i += 1;
            }
            let word: String = chars[start..i].iter().collect::<String>().to_ascii_lowercase();
            push_unique(&mut tokens, &mut seen, word);
        } else if is_cjk(ch) {
            let start = i;
            i += 1;
            while i < chars.len() && is_cjk(chars[i]) {
                i += 1;
            }
            let slice = &chars[start..i];
            let full: String = slice.iter().collect();
            push_unique(&mut tokens, &mut seen, full);
            if expand_cjk_bigrams && slice.len() >= 3 {
                for window in slice.windows(2) {
                    let bigram: String = window.iter().collect();
                    push_unique(&mut tokens, &mut seen, bigram);
                }
            }
        } else if ch.is_alphanumeric() {
            let start = i;
            i += 1;
            while i < chars.len() && chars[i].is_alphanumeric() && !chars[i].is_ascii() && !is_cjk(chars[i]) {
                i += 1;
            }
            let word: String = chars[start..i].iter().flat_map(|c| c.to_lowercase()).collect();
            push_unique(&mut tokens, &mut seen, word);
        } else {
            i += 1;
        }
    }

    tokens
}

pub(crate) fn tokenize_query(query: &str) -> Vec<String> {
    let raw = tokenize(query, true);
    let filtered: Vec<String> = raw
        .iter()
        .filter(|token| !is_query_stopword(token))
        .cloned()
        .collect();
    if filtered.is_empty() {
        raw
    } else {
        filtered
    }
}

fn contains_ignore_case(haystack_lower: &str, needle_lower: &str) -> bool {
    !needle_lower.is_empty() && haystack_lower.contains(needle_lower)
}

fn token_matches_identifier(id_lower: &str, id_tokens: &[String], token: &str) -> u32 {
    if id_tokens.iter().any(|t| t == token) {
        return 2;
    }
    if token.chars().count() >= 2 && id_lower.contains(token) {
        return 1;
    }
    0
}

fn server_matches_filter(server_name: &str, filter: &str) -> bool {
    let filter_trimmed = filter.trim();
    if filter_trimmed.is_empty() {
        return true;
    }
    let server_lower = server_name.to_lowercase();
    let filter_lower = filter_trimmed.to_lowercase();
    if server_lower == filter_lower || server_lower.contains(&filter_lower) {
        return true;
    }
    let server_norm = normalize_identifier(server_name);
    let filter_norm = normalize_identifier(filter_trimmed);
    if !filter_norm.is_empty() && (server_norm == filter_norm || server_norm.contains(&filter_norm)) {
        return true;
    }
    let server_tokens = tokenize(server_name, false);
    let query_tokens = tokenize_query(filter_trimmed);
    !query_tokens.is_empty()
        && query_tokens
            .iter()
            .any(|token| token_matches_identifier(&server_lower, &server_tokens, token) > 0)
}

fn score_server_for_query(candidate: &ServerSearchCandidate, query: &str) -> u32 {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return 0;
    }
    let query_lower = trimmed.to_lowercase();
    let query_norm = normalize_identifier(trimmed);
    let server_lower = candidate.server_name.to_lowercase();
    let server_norm = normalize_identifier(&candidate.server_name);
    let summary_lower = candidate.summary.to_lowercase();

    let mut score = 0u32;

    if server_lower == query_lower || (!query_norm.is_empty() && server_norm == query_norm) {
        score += 1000;
    } else if contains_ignore_case(&server_lower, &query_lower)
        || (query_norm.chars().count() >= 2 && server_norm.contains(&query_norm))
    {
        score += 220;
    }

    if contains_ignore_case(&summary_lower, &query_lower) {
        score += 120;
    }

    // Check direct substring match against any tool inside this server.
    let mut best_tool_phrase = 0u32;
    for tool in &candidate.tools {
        let tool_lower = tool.tool_name.to_lowercase();
        let tool_norm = normalize_identifier(&tool.tool_name);
        if tool_lower == query_lower || (!query_norm.is_empty() && tool_norm == query_norm) {
            best_tool_phrase = best_tool_phrase.max(180);
        } else if contains_ignore_case(&tool_lower, &query_lower)
            || (query_norm.chars().count() >= 2 && tool_norm.contains(&query_norm))
        {
            best_tool_phrase = best_tool_phrase.max(110);
        } else if contains_ignore_case(&tool.summary.to_lowercase(), &query_lower)
            || contains_ignore_case(&tool.raw_description.to_lowercase(), &query_lower)
        {
            best_tool_phrase = best_tool_phrase.max(70);
        } else if tool.param_names.iter().any(|p| {
            let pl = p.to_lowercase();
            let pn = normalize_identifier(p);
            pl == query_lower
                || (!query_norm.is_empty() && pn == query_norm)
                || (query_norm.chars().count() >= 3 && pn.contains(&query_norm))
        }) {
            best_tool_phrase = best_tool_phrase.max(55);
        }
    }
    score += best_tool_phrase;

    let query_tokens = tokenize_query(trimmed);
    if !query_tokens.is_empty() {
        let server_tokens = tokenize(&candidate.server_name, false);
        let prepared_tools: Vec<(String, Vec<String>, String, String, Vec<(String, Vec<String>)>)> = candidate
            .tools
            .iter()
            .map(|t| {
                let param_tokens = t
                    .param_names
                    .iter()
                    .map(|p| (p.to_lowercase(), tokenize(p, false)))
                    .collect();
                (
                    t.tool_name.to_lowercase(),
                    tokenize(&t.tool_name, false),
                    t.summary.to_lowercase(),
                    t.raw_description.to_lowercase(),
                    param_tokens,
                )
            })
            .collect();

        let mut matched_tokens = 0u32;
        for token in &query_tokens {
            let mut token_score = 0u32;
            match token_matches_identifier(&server_lower, &server_tokens, token) {
                2 => token_score = token_score.max(48),
                1 => token_score = token_score.max(30),
                _ => {}
            }
            if contains_ignore_case(&summary_lower, token) {
                token_score = token_score.max(26);
            }
            for (tool_lower, tool_tokens, tool_summary, tool_raw, param_tokens) in &prepared_tools {
                match token_matches_identifier(tool_lower, tool_tokens, token) {
                    2 => token_score = token_score.max(34),
                    1 => token_score = token_score.max(22),
                    _ => {}
                }
                if contains_ignore_case(tool_summary, token) {
                    token_score = token_score.max(18);
                } else if contains_ignore_case(tool_raw, token) {
                    token_score = token_score.max(14);
                } else if param_tokens
                    .iter()
                    .any(|(pl, pt)| token_matches_identifier(pl, pt, token) > 0)
                {
                    token_score = token_score.max(11);
                }
            }
            if token_score > 0 {
                matched_tokens += 1;
                score += token_score;
            }
        }

        if matched_tokens > 0 {
            score += (matched_tokens * 36) / (query_tokens.len() as u32);
            if matched_tokens >= 2 {
                score += (matched_tokens - 1) * 14;
            }
        }
    }

    score
}

pub(crate) fn search_servers(
    candidates: &[ServerSearchCandidate],
    queries: &[String],
    max_results: usize,
) -> Vec<usize> {
    if queries.is_empty() || queries.iter().any(|q| is_list_all_query(q)) {
        let mut all: Vec<usize> = (0..candidates.len()).collect();
        all.sort_by(|&a, &b| candidates[a].server_name.cmp(&candidates[b].server_name));
        return all;
    }

    let mut scores: HashMap<usize, (u32, u32)> = HashMap::new();
    for query in queries {
        for (idx, candidate) in candidates.iter().enumerate() {
            let s = score_server_for_query(candidate, query);
            if s > 0 {
                let entry = scores.entry(idx).or_insert((0, 0));
                entry.0 = entry.0.max(s);
                entry.1 += 1;
            }
        }
    }

    let mut ranked: Vec<(usize, u32)> = scores
        .into_iter()
        .map(|(idx, (best, hits))| (idx, best + hits.saturating_sub(1) * 12))
        .collect();
    ranked.sort_by(|&(idx_a, score_a), &(idx_b, score_b)| {
        Reverse(score_a)
            .cmp(&Reverse(score_b))
            .then_with(|| candidates[idx_a].server_name.cmp(&candidates[idx_b].server_name))
    });
    ranked.truncate(max_results);
    ranked.into_iter().map(|(idx, _)| idx).collect()
}

fn is_exact_tool_match(candidate: &ToolSearchCandidate, keyword: &str, has_server_prefix: bool) -> bool {
    let trimmed = keyword.trim();
    if trimmed.is_empty() {
        return false;
    }
    if candidate.tool_name.eq_ignore_ascii_case(trimmed) {
        return true;
    }
    let candidate_norm = normalize_identifier(&candidate.tool_name);
    let keyword_norm = normalize_identifier(trimmed);
    if keyword_norm.chars().count() < 2 || candidate_norm != keyword_norm {
        return false;
    }
    // Match `web_fetch` <-> `webFetch` <-> `web fetch`, while avoiding accidental match on long sentences.
    has_server_prefix || trimmed.split_whitespace().count() <= 3
}

fn score_tool_for_query(
    candidate: &ToolSearchCandidate,
    query: &str,
    include_server_name: bool,
) -> u32 {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return 0;
    }
    let query_lower = trimmed.to_lowercase();
    let query_norm = normalize_identifier(trimmed);
    let tool_lower = candidate.tool_name.to_lowercase();
    let tool_norm = normalize_identifier(&candidate.tool_name);
    let server_lower = candidate.server_name.to_lowercase();
    let summary_lower = candidate.summary.to_lowercase();
    let raw_lower = candidate.raw_description.to_lowercase();

    let mut score = 0u32;

    if contains_ignore_case(&tool_lower, &query_lower)
        || (query_norm.chars().count() >= 2 && tool_norm.contains(&query_norm))
    {
        score += 120;
    }
    if contains_ignore_case(&summary_lower, &query_lower) {
        score += 75;
    }
    if contains_ignore_case(&raw_lower, &query_lower) {
        score += 55;
    }
    if candidate.param_names.iter().any(|p| {
        let pl = p.to_lowercase();
        let pn = normalize_identifier(p);
        pl == query_lower
            || (!query_norm.is_empty() && pn == query_norm)
            || (query_norm.chars().count() >= 3 && pn.contains(&query_norm))
    }) {
        score += 40;
    }
    if include_server_name && contains_ignore_case(&server_lower, &query_lower) {
        score += 32;
    }

    let query_tokens = tokenize_query(trimmed);
    if !query_tokens.is_empty() {
        let tool_tokens = tokenize(&candidate.tool_name, false);
        let param_tokens: Vec<(String, Vec<String>)> = candidate
            .param_names
            .iter()
            .map(|p| (p.to_lowercase(), tokenize(p, false)))
            .collect();
        let server_tokens = if include_server_name {
            tokenize(&candidate.server_name, false)
        } else {
            Vec::new()
        };

        let mut matched_tokens = 0u32;
        for token in &query_tokens {
            let mut token_score = 0u32;
            match token_matches_identifier(&tool_lower, &tool_tokens, token) {
                2 => token_score = token_score.max(42),
                1 => token_score = token_score.max(24),
                _ => {}
            }
            if contains_ignore_case(&summary_lower, token) {
                token_score = token_score.max(22);
            }
            if contains_ignore_case(&raw_lower, token) {
                token_score = token_score.max(16);
            }
            for (pl, pt) in &param_tokens {
                match token_matches_identifier(pl, pt, token) {
                    2 => token_score = token_score.max(15),
                    1 => token_score = token_score.max(10),
                    _ => {}
                }
            }
            if include_server_name {
                match token_matches_identifier(&server_lower, &server_tokens, token) {
                    2 => token_score = token_score.max(14),
                    1 => token_score = token_score.max(10),
                    _ => {}
                }
            }
            if token_score > 0 {
                matched_tokens += 1;
                score += token_score;
            }
        }

        if matched_tokens > 0 {
            score += (matched_tokens * 44) / (query_tokens.len() as u32);
            if matched_tokens >= 2 {
                score += (matched_tokens - 1) * 18;
            }
        }
    }

    score
}

pub(crate) fn search_and_select_tools(
    candidates: &[ToolSearchCandidate],
    selectors: &[String],
    server_filter: Option<&str>,
    max_fuzzy: usize,
    max_more_candidates: usize,
) -> ToolSelectionResult {
    let mut exact_indices = Vec::new();
    let mut exact_set = HashSet::new();
    let mut fuzzy_scores: HashMap<usize, (u32, u32)> = HashMap::new();

    for selector in selectors {
        let (selector_server, keyword) = parse_tool_selector(selector);
        if keyword.trim().is_empty() {
            continue;
        }
        let eligible: Vec<usize> = candidates
            .iter()
            .enumerate()
            .filter(|(_, c)| {
                server_filter.is_none_or(|f| server_matches_filter(&c.server_name, f))
                    && selector_server
                        .as_deref()
                        .is_none_or(|f| server_matches_filter(&c.server_name, f))
            })
            .map(|(idx, _)| idx)
            .collect();

        let mut matched_exact = false;
        for &idx in &eligible {
            if is_exact_tool_match(&candidates[idx], &keyword, selector_server.is_some()) {
                matched_exact = true;
                if exact_set.insert(idx) {
                    exact_indices.push(idx);
                }
            }
        }
        if matched_exact {
            continue;
        }

        let include_server = selector_server.is_none() && server_filter.is_none();
        for &idx in &eligible {
            let s = score_tool_for_query(&candidates[idx], &keyword, include_server);
            if s > 0 {
                let entry = fuzzy_scores.entry(idx).or_insert((0, 0));
                entry.0 = entry.0.max(s);
                entry.1 += 1;
            }
        }
    }

    let mut ranked_fuzzy: Vec<(usize, u32)> = fuzzy_scores
        .into_iter()
        .filter(|(idx, _)| !exact_set.contains(idx))
        .map(|(idx, (best, hits))| (idx, best + hits.saturating_sub(1) * 10))
        .collect();
    ranked_fuzzy.sort_by(|&(idx_a, score_a), &(idx_b, score_b)| {
        Reverse(score_a)
            .cmp(&Reverse(score_b))
            .then_with(|| candidates[idx_a].server_name.cmp(&candidates[idx_b].server_name))
            .then_with(|| candidates[idx_a].tool_name.cmp(&candidates[idx_b].tool_name))
    });

    let truncated = ranked_fuzzy.len() > max_fuzzy;
    let mut selected_indices = exact_indices;
    for (idx, _) in ranked_fuzzy.iter().take(max_fuzzy) {
        selected_indices.push(*idx);
    }

    let more_candidates = if truncated {
        ranked_fuzzy
            .iter()
            .skip(max_fuzzy)
            .take(max_more_candidates)
            .map(|&(idx, _)| {
                (
                    candidates[idx].server_name.clone(),
                    candidates[idx].tool_name.clone(),
                )
            })
            .collect()
    } else {
        Vec::new()
    };

    ToolSelectionResult {
        selected_indices,
        truncated,
        more_candidates,
    }
}

/// Format compact inline tool-name preview appended to a server's catalog line.
pub(crate) fn format_server_tool_preview(tool_names: &[&str], limit: usize) -> String {
    if tool_names.is_empty() || limit == 0 {
        return String::new();
    }
    if tool_names.len() <= limit {
        format!("（工具：{}）", tool_names.join(", "))
    } else {
        format!(
            "（共 {} 个工具，含：{} 等）",
            tool_names.len(),
            tool_names[..limit].join(", ")
        )
    }
}

/// Format a helpful no-match message for `load_mcp_server` including available server names.
pub(crate) fn format_server_not_found_message(queries: &[String], available_servers: &[String]) -> String {
    let query_display = if queries.len() == 1 {
        format!("'{}'", queries[0])
    } else {
        format!("{queries:?}")
    };
    if available_servers.is_empty() {
        return format!("未找到与 {query_display} 匹配的 MCP 工具集，当前没有已启用的外部 MCP 工具集。");
    }
    let list = available_servers.join("、");
    format!(
        "未找到与 {query_display} 匹配的 MCP 工具集。当前可用工具集：[{list}]。请直接使用上述名称、传空字符串 \"\" 列出全部工具集，或改用更简短的单个关键词重试。"
    )
}

/// Format a helpful no-match message for `load_mcp_tool` without misleadingly asking for "more specific keywords".
pub(crate) fn format_tool_not_found_message(
    selectors: &[String],
    server_filter: Option<&str>,
    available_servers: &[String],
    filtered_server_tools: &[String],
) -> String {
    if let Some(filter) = server_filter.filter(|f| !f.trim().is_empty()) {
        if !filtered_server_tools.is_empty() {
            let preview: Vec<&str> = filtered_server_tools.iter().take(20).map(String::as_str).collect();
            let suffix = if filtered_server_tools.len() > 20 { " 等" } else { "" };
            return format!(
                "在工具集 '{filter}' 下未找到与 {selectors:?} 匹配的工具。该工具集包含：[{}]{suffix}。请直接传入精确的工具名或 `server::tool` 重试。",
                preview.join("、")
            );
        }
    }
    if available_servers.is_empty() {
        return format!("未找到与 {selectors:?} 匹配的 MCP 工具，当前没有可动态加载的外部工具。");
    }
    let list = available_servers.join("、");
    format!(
        "未找到与 {selectors:?} 匹配的 MCP 工具。请改用 1~2 个简短的核心关键词、先调用 load_mcp_server 查看目标工具集列表，或直接传精确的 `server::tool` 名称。当前可用工具集：[{list}]。"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(server: &str, name: &str, summary: &str, raw: &str) -> ToolSearchCandidate {
        ToolSearchCandidate {
            server_name: server.into(),
            tool_name: name.into(),
            summary: summary.into(),
            raw_description: raw.into(),
            param_names: Vec::new(),
        }
    }

    #[test]
    fn tokenize_handles_camel_snake_and_cjk_bigrams() {
        let en = tokenize("getPullRequest_diff webFetch", true);
        assert_eq!(en, vec!["get", "pull", "request", "diff", "web", "fetch"]);

        let zh = tokenize("飞书日历日程", true);
        assert!(zh.contains(&"飞书日历日程".to_string()));
        assert!(zh.contains(&"飞书".to_string()));
        assert!(zh.contains(&"日历".to_string()));
        assert!(zh.contains(&"日程".to_string()));
    }

    #[test]
    fn multi_keyword_chinese_query_finds_relevant_tools_instead_of_failing() {
        let candidates = vec![
            tool("Feishu", "create_calendar_event", "创建飞书日历日程和会议邀请", "Create a calendar event"),
            tool("Feishu", "send_message", "发送飞书即时消息给用户或群聊", "Send an IM message"),
            tool("Search", "web_fetch", "抓取网页正文内容并返回 Markdown", "Fetch web page"),
        ];

        let result = search_and_select_tools(
            &candidates,
            &["飞书 日历 会议 预定".to_string()],
            None,
            8,
            12,
        );

        assert!(!result.selected_indices.is_empty());
        assert_eq!(result.selected_indices[0], 0);
    }

    #[test]
    fn english_query_matches_raw_description_even_when_summary_is_chinese() {
        let candidates = vec![
            tool("GitHub", "create_pr_review", "提交代码审查意见", "Submit a pull request review comment"),
            tool("Search", "web_search", "联网检索公开信息", "Search the web"),
        ];

        let result = search_and_select_tools(
            &candidates,
            &["pull request review comment".to_string()],
            None,
            8,
            12,
        );

        assert_eq!(result.selected_indices, vec![0]);
    }

    #[test]
    fn exact_selector_does_not_pull_in_unrelated_fuzzy_matches() {
        let candidates = vec![
            tool("Operation", "read_file", "读取文件内容", "Read file"),
            tool("Operation", "read_directory", "列出目录", "Read directory"),
            tool("Operation", "write_file", "写入文件内容", "Write file"),
        ];

        let result = search_and_select_tools(
            &candidates,
            &["Operation::read_file".to_string()],
            None,
            8,
            12,
        );

        assert_eq!(result.selected_indices, vec![0]);
        assert!(!result.truncated);
    }

    #[test]
    fn space_separated_identifier_matches_snake_case_tool_name() {
        let candidates = vec![
            tool("Search", "web_fetch", "抓取网页", "Fetch URL"),
            tool("Search", "web_search", "搜索网页", "Search web"),
        ];

        let result = search_and_select_tools(
            &candidates,
            &["web fetch".to_string()],
            None,
            8,
            12,
        );

        assert_eq!(result.selected_indices, vec![0]);
    }

    #[test]
    fn broad_fuzzy_search_caps_at_top_k_and_reports_more_candidates() {
        let candidates: Vec<ToolSearchCandidate> = (0..15)
            .map(|i| tool("Ops", &format!("file_op_{i}"), "文件处理工具", "File operation"))
            .collect();

        let result = search_and_select_tools(
            &candidates,
            &["file".to_string()],
            None,
            8,
            12,
        );

        assert_eq!(result.selected_indices.len(), 8);
        assert!(result.truncated);
        assert_eq!(result.more_candidates.len(), 7);
    }

    #[test]
    fn server_search_matches_nested_tool_names_and_supports_list_all() {
        let servers = vec![
            ServerSearchCandidate {
                server_name: "Feishu".into(),
                summary: "飞书办公消息与文档".into(),
                tools: vec![ServerToolSnippet {
                    tool_name: "list_approvals".into(),
                    summary: "查询飞书审批单据".into(),
                    raw_description: "List approval tasks".into(),
                    param_names: Vec::new(),
                }],
            },
            ServerSearchCandidate {
                server_name: "Search".into(),
                summary: "联网检索".into(),
                tools: vec![ServerToolSnippet {
                    tool_name: "web_search".into(),
                    summary: "搜索网页".into(),
                    raw_description: "Web search".into(),
                    param_names: Vec::new(),
                }],
            },
        ];

        // Server summary didn't mention "审批", but its nested tool did.
        assert_eq!(search_servers(&servers, &["审批".to_string()], 10), vec![0]);
        assert_eq!(search_servers(&servers, &["approval".to_string()], 10), vec![0]);
        // Wildcard / empty returns all servers sorted by name.
        assert_eq!(search_servers(&servers, &["".to_string()], 10), vec![0, 1]);
        assert_eq!(search_servers(&servers, &["*".to_string()], 10), vec![0, 1]);
    }

    #[test]
    fn format_server_tool_preview_handles_short_and_long_lists() {
        assert_eq!(format_server_tool_preview(&[], 10), "");
        assert_eq!(
            format_server_tool_preview(&["a", "b"], 10),
            "（工具：a, b）"
        );
        assert_eq!(
            format_server_tool_preview(&["a", "b", "c", "d"], 2),
            "（共 4 个工具，含：a, b 等）"
        );
    }

    #[test]
    fn not_found_messages_guide_model_without_asking_for_more_specific_keywords() {
        let msg = format_tool_not_found_message(
            &["飞书 日历 会议".to_string()],
            None,
            &["Feishu".to_string(), "Search".to_string()],
            &[],
        );
        assert!(msg.contains("Feishu"));
        assert!(msg.contains("Search"));
        assert!(!msg.contains("more specific"));

        let scoped = format_tool_not_found_message(
            &["foo".to_string()],
            Some("Feishu"),
            &["Feishu".to_string()],
            &["send_message".to_string(), "create_event".to_string()],
        );
        assert!(scoped.contains("send_message"));
        assert!(scoped.contains("create_event"));
    }

    #[test]
    fn search_matches_top_level_parameter_names_even_when_summary_omits_them() {
        let mut runway_video = tool("Runway", "generate_video", "生成视频", "Generate video");
        runway_video.param_names = vec![
            "promptText".into(),
            "duration".into(),
            "startFrame".into(),
            "endFrame".into(),
            "referenceVideo".into(),
        ];
        let candidates = vec![
            runway_video,
            tool("Runway", "generate_music", "生成音乐", "Generate music"),
        ];

        let res = search_and_select_tools(
            &candidates,
            &["reference video".to_string()],
            None,
            8,
            12,
        );
        assert_eq!(res.selected_indices, vec![0]);

        let by_end_frame = search_and_select_tools(
            &candidates,
            &["endFrame".to_string()],
            None,
            8,
            12,
        );
        assert_eq!(by_end_frame.selected_indices, vec![0]);
    }
}
