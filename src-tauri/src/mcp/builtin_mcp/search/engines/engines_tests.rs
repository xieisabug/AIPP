use super::{bing::BingEngine, google::GoogleEngine};
use crate::mcp::builtin_mcp::templates::get_builtin_tools_for_command;

#[test]
fn test_search_contract_keeps_order_limits_and_formats() {
    let tools = get_builtin_tools_for_command("aipp:search");
    let names: Vec<_> = tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["search_http", "search_web", "fetch_url"]);
    let limits = &tools[0].input_schema["properties"]["max_results"];
    assert_eq!(limits["maximum"], 20);
    assert_eq!(limits["default"], 5);
    assert_eq!(tools[1].input_schema["properties"]["result_type"]["default"], "markdown");
    assert_eq!(tools[2].input_schema["required"][0], "url");
}

#[test]
fn test_search_fallback_selectors_and_google_redirect() {
    let bing = BingEngine::parse_search_results(
        r#"<ol id="b_results"><li class="b_algo"><h2><a href="/local"> </a></h2>
        <a class="b_title" href="https://example.org"> 备用 <b>标题</b></a></li></ol>"#, "查询");
    assert_eq!(bing.items[0].title, "备用 标题");
    assert_eq!(bing.items[0].url, "https://example.org");
    let google = GoogleEngine::parse_search_results(
        r#"<div class="g"><a href="/url?q=https%3A%2F%2Fexample.org%2Fx&amp;source=y">
        <h3>搜索</h3></a></div>"#, "查询");
    assert_eq!(google.items[0].url, "https://example.org/x");
}
