//! Keep the authenticated URI below rmcp. Its built-in reqwest adapter can log
//! remote headers and retain URLs in errors before the caller can redact them.
use super::*;
use futures::StreamExt;
use reqwest::{Method, Response, StatusCode};
use std::collections::BTreeMap;

pub(super) const REJECTED: &str = "服务拒绝了当前凭据，请重新填写 Key 并连接";
type Error = StreamableHttpError<reqwest::Error>;
const SESSION: &str = "mcp-session-id";

fn failure(message: &'static str) -> Error {
    Error::UnexpectedServerResponse(message.into())
}

// Limit the bytes retained for one event before the SSE parser buffers lines.
// A CRLF split over two chunks is one delimiter, never an empty line.
#[derive(Default)]
pub(super) struct EventSize {
    bytes: usize,
    in_line: bool,
    after_cr: bool,
}

impl EventSize {
    pub(super) fn check(&mut self, chunk: &[u8], max: usize) -> Result<(), sse_stream::Error> {
        for &byte in chunk {
            if std::mem::take(&mut self.after_cr) && byte == b'\n' { continue; }
            let newline = matches!(byte, b'\r' | b'\n');
            self.after_cr = byte == b'\r';
            if newline && !self.in_line {
                self.bytes = 0;
                continue;
            }
            self.in_line = !newline;
            if self.bytes >= max { return Err(sse_stream::Error::InvalidLine); }
            self.bytes += 1;
        }
        Ok(())
    }
}

pub(super) async fn read_json(mut response: Response, max_size: usize) -> Result<serde_json::Value, Error> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| failure("MCP 响应读取失败"))? {
        if chunk.len() > max_size - body.len() {
            return Err(Error::ResponseBodyTooLarge { max_size });
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).map_err(|_| failure("MCP 响应格式无效"))
}

pub(super) struct QueryAuth {
    endpoint: String,
    params: BTreeMap<String, String>,
    redactor: ResponseRedactor,
}

impl QueryAuth {
    pub(super) fn new(endpoint: &str, params: BTreeMap<String, String>, sensitive: &mut Vec<String>) -> Result<Self, String> {
        let mut url = crate::mcp::apps::catalog::public_https(endpoint)?;
        for (name, value) in &params {
            url.set_query(None);
            url.query_pairs_mut().append_pair(name, value);
            let encoded = url.query().and_then(|pair| pair.split_once('=')).ok_or("凭据编码失败")?.1;
            sensitive.push(value.clone());
            sensitive.push(encoded.to_owned());
            sensitive.push(encoded.replace('+', "%20"));
        }
        Ok(Self { endpoint: endpoint.into(), params, redactor: ResponseRedactor::new(sensitive.iter().cloned()) })
    }

    async fn send(&self, client: &AuthAwareClient, uri: &str, method: Method, session: Option<&str>,
        headers: HeaderMap, body: Option<&ClientJsonRpcMessage>) -> Result<Response, Error> {
        if uri != self.endpoint { return Err(failure("MCP 凭据目标已变化")); }
        let mut url = reqwest::Url::parse(uri).map_err(|_| failure("MCP 凭据目标无效"))?;
        url.query_pairs_mut().extend_pairs(&self.params);
        let mut request = client.inner.request(method, url).headers(headers)
            .header("accept", "text/event-stream, application/json");
        if let Some(session) = session { request = request.header(SESSION, session); }
        if let Some(body) = body { request = request.json(body); }
        let response = request.send().await.map_err(|_| failure("MCP 网络请求失败"))?;
        match response.status() {
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                client.signal.rejected.store(true, Ordering::SeqCst);
                Err(failure(REJECTED))
            }
            StatusCode::METHOD_NOT_ALLOWED if body.is_none() => Ok(response),
            status if status.is_success() => Ok(response),
            status if status.is_redirection() => Err(failure("已阻止 MCP 服务重定向")),
            status => Err(Error::UnexpectedServerResponse(format!("MCP 服务返回 HTTP {}", status.as_u16()).into())),
        }
    }

    fn stream(&self, response: Response, max_event_size: usize) -> BoxedSseResponse {
        let redactor = self.redactor.clone();
        let chunks = futures::stream::try_unfold(
            (response, EventSize::default()),
            move |(mut response, mut size)| async move {
                let Some(chunk) = response.chunk().await.map_err(|_| sse_stream::Error::InvalidLine)? else {
                    return Ok::<_, sse_stream::Error>(None);
                };
                size.check(&chunk, max_event_size)?;
                Ok(Some((chunk, (response, size))))
            },
        );
        sse_stream::SseStream::from_bytes_stream(chunks).map(move |event| {
            let mut event = event.map_err(|_| sse_stream::Error::InvalidLine)?;
            for text in [&mut event.data, &mut event.event, &mut event.id].into_iter().flatten() {
                *text = redactor.clean(text);
            }
            Ok(event)
        }).boxed()
    }

    pub(super) async fn post(&self, client: &AuthAwareClient, uri: &str, message: ClientJsonRpcMessage,
        session: Option<Arc<str>>, headers: HashMap<HeaderName, HeaderValue>,
        limits: StreamableHttpResponseLimits) -> Result<StreamableHttpPostResponse, Error> {
        let response = self.send(client, uri, Method::POST, session.as_deref(), headers.into_iter().collect(), Some(&message)).await?;
        if matches!(response.status(), StatusCode::ACCEPTED | StatusCode::NO_CONTENT) {
            return Ok(StreamableHttpPostResponse::Accepted);
        }
        let session = response.headers().get(SESSION).and_then(|v| v.to_str().ok()).map(|v| self.redactor.clean(v));
        let mime = response.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or_default();
        if mime.starts_with("text/event-stream") {
            return Ok(StreamableHttpPostResponse::Sse(self.stream(response, limits.max_sse_event_size), session));
        }
        if !mime.starts_with("application/json") { return Err(Error::UnexpectedContentType(None)); }
        let mut value = read_json(response, limits.max_json_response_size).await?;
        self.redactor.clean_json(&mut value);
        let message = serde_json::from_value(value).map_err(|_| failure("MCP 响应格式无效"))?;
        Ok(StreamableHttpPostResponse::Json(message, session))
    }

    pub(super) async fn get(&self, client: &AuthAwareClient, uri: &str, session: Option<&str>, last: Option<String>,
        mut headers: HeaderMap, max_event_size: usize) -> Result<BoxedSseResponse, Error> {
        if let Some(last) = last {
            headers.insert("last-event-id", HeaderValue::from_str(&last).map_err(|_| failure("MCP 事件标识无效"))?);
        }
        let response = self.send(client, uri, Method::GET, session, headers, None).await?;
        if response.status() == StatusCode::METHOD_NOT_ALLOWED { return Err(Error::ServerDoesNotSupportSse); }
        Ok(self.stream(response, max_event_size))
    }

    pub(super) async fn delete(&self, client: &AuthAwareClient, uri: &str, session: &str, headers: HeaderMap) -> Result<(), Error> {
        self.send(client, uri, Method::DELETE, Some(session), headers, None).await?;
        Ok(())
    }
}
