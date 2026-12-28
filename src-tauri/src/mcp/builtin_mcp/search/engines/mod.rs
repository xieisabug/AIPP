pub mod base;
pub mod bing;
pub mod duckduckgo;
pub mod google;
pub mod kagi;

#[cfg(test)]
mod engines_tests;

use scraper::Selector;

pub(super) fn first_text_in(root: scraper::ElementRef<'_>, selectors: &[&str]) -> Option<String> {
    for sel in selectors {
        if let Ok(selector) = Selector::parse(sel) {
            if let Some(node) = root.select(&selector).next() {
                let text = node.text().collect::<String>();
                let text = text.trim();
                if !text.is_empty() {
                    return Some(text.to_string());
                }
            }
        }
    }
    None
}

/// 在元素内按选择器列表找到首个链接的真实 URL
pub(super) fn first_href_in(root: scraper::ElementRef<'_>, selectors: &[&str]) -> Option<String> {
    for sel in selectors {
        if let Ok(selector) = Selector::parse(sel) {
            for node in root.select(&selector) {
                if let Some(href) = node.value().attr("href") {
                    if href.starts_with("http") {
                        return Some(href.to_string());
                    }
                }
            }
        }
    }
    None
}
