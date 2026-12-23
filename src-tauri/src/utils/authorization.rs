use base64::Engine;

pub(crate) enum Authorization {
    Member,
    Mcp(bool),
}

/// Browser page shown on the loopback callback. Self-contained (inline CSS, embedded logo) because it is
/// served from a one-shot socket with no other routes. The token exchange happens after this page is sent,
/// so success only means "authorization received"; failure details stay in AIPP instead of being echoed here.
pub(crate) fn response(result: Authorization) -> String {
    const CHECK: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="3" stroke-linecap="round" stroke-linejoin="round"><path d="M20 6 9 17l-5-5"/></svg>"#;
    const CROSS: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="3" stroke-linecap="round" stroke-linejoin="round"><path d="M18 6 6 18M6 6l12 12"/></svg>"#;
    let (state, icon, title, message) = match result {
        Authorization::Member => ("ok", CHECK, "已收到登录授权", "请返回 AIPP 查看同步空间，继续完成设置。"),
        Authorization::Mcp(true) => ("ok", CHECK, "授权已完成", "已收到服务的授权，请回到 AIPP 完成连接。"),
        Authorization::Mcp(false) => ("error", CROSS, "授权未完成", "授权被拒绝或已失效，请回到 AIPP 查看原因并重试。"),
    };
    let logo = base64::engine::general_purpose::STANDARD.encode(include_bytes!("../../icons/128x128.png"));
    let body = include_str!("authorization.html")
        .replace("{{STATE}}", state).replace("{{ICON}}", icon)
        .replace("{{TITLE}}", title).replace("{{MESSAGE}}", message).replace("{{LOGO}}", &logo);
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nCache-Control: no-store\r\n\
         Referrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'none'; img-src data:; style-src 'unsafe-inline'; frame-ancestors 'none'\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()
    )
}

#[test]
fn member_authorization_is_self_contained_and_does_not_promise_sync() {
    let page = response(Authorization::Member);
    let (headers, body) = page.split_once("\r\n\r\n").unwrap();
    assert!(headers.contains(&format!("Content-Length: {}", body.len())));
    assert!(headers.contains("no-store"));
    assert!(body.contains("已收到登录授权") && body.contains("请返回 AIPP"));
    assert!(body.contains("data:image/png;base64,") && !body.contains("{{"));
}
