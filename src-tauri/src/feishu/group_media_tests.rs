use super::*;

#[tokio::test]
async fn test_file_download_reads_original_binary_from_the_message_resource() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut reader = BufReader::new(&mut socket);
        let mut headers = String::new();
        while !headers.ends_with("\r\n\r\n") {
            assert!(reader.read_line(&mut headers).await.unwrap() > 0);
        }
        assert!(headers.starts_with("GET /open-apis/im/v1/messages/om_test/resources/file_test?type=file HTTP/1.1"));
        assert!(headers.to_lowercase().contains("authorization: bearer test-token\r\n"));
        socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: 4\r\nConnection: close\r\n\r\n\x00\xfe\x09\xff").await.unwrap();
    });
    crate::ensure_rustls_crypto_provider();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let (_, mut resources) = parse("file", r#"{"file_key":"file_test","file_name":"样品.bin"}"#).unwrap().unwrap();
    let item = resources.pop().unwrap();
    let response = fetch_resource(&client, &base, "test-token", "om_test", &item).await.unwrap();
    let (name, mime, bytes) = read_resource(response, item).await.unwrap();
    assert_eq!(name, "样品.bin");
    assert_eq!(mime, "application/octet-stream");
    assert_eq!(bytes, [0, 254, 9, 255]);
    server.await.unwrap();
}

#[test]
fn test_location_and_task_keep_the_native_message_contents() {
    let (location, files) = parse("location", r#"{"name":"会场","latitude":"30.1","longitude":"120.2"}"#).unwrap().unwrap();
    assert_eq!(location, "位置 会场（30.1, 120.2）");
    assert!(files.is_empty());
    let task = json!({"summary":{"content":[[{"tag":"text","text":"核对图纸"},{"tag":"img","image_key":"img_task"}]]}});
    let (body, files) = parse("todo", &task.to_string()).unwrap().unwrap();
    assert_eq!(body, "待办 核对图纸");
    assert_eq!(files[0].key, "img_task");
}

#[test]
fn test_rich_text_preserves_body_and_resource_order() {
    let post = json!({"title":"进度","content":[[
        {"tag":"at","user_id":"@_user_1"},{"tag":"text","text":" 请审阅"},
        {"tag":"img","image_key":"img_one"}
    ],[{"tag":"media","file_key":"vid_two"}]]});
    let (text, items) = parse("post", &post.to_string()).unwrap().unwrap();
    assert_eq!(text, "进度\n@_user_1 请审阅");
    assert_eq!(items.len(), 2);
    assert_eq!((&*items[0].key, items[0].kind), ("img_one","image"));
    assert_eq!((&*items[1].key, items[1].kind), ("vid_two","file"));
}

#[test]
fn test_resource_key_and_filename_are_read_from_the_message() {
    let (_, items) = parse("file", r#"{"file_key":"test_key","file_name":"原始表格.xlsx"}"#).unwrap().unwrap();
    assert_eq!(items[0].name, "原始表格.xlsx");
    assert_eq!(items[0].key, "test_key");
    assert!(parse("image", r#"{"file_key":"bad"}"#).is_err());
    assert!(parse("sticker", "{}").unwrap().is_none());
}
