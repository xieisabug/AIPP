use super::*;
use chrono::Local;
use mockito::mock;

#[tokio::test]
async fn test_parse_current_date() {
    let template_engine = TemplateEngine::new();
    let result = template_engine.parse("test !current_date test", &HashMap::new()).await;
    println!("result : {}", result);
    assert_eq!(result.contains(&Local::now().format("%Y-%m-%d").to_string()), true);

    let result2 = template_engine.parse("test !cd test", &HashMap::new()).await;
    println!("result2 : {}", result2);
    assert_eq!(result2.contains(&Local::now().format("%Y-%m-%d").to_string()), true);

    let result3 = template_engine.parse("test!cd()test", &HashMap::new()).await;
    println!("result3 : {}", result3);
    assert_eq!(result3.contains(&Local::now().format("%Y-%m-%d").to_string()), true);
}

#[tokio::test]
async fn test_parse_sub_start() {
    let template_engine = TemplateEngine::new();
    let result =
        template_engine.parse("test !sub_start(123123123123,3) test", &HashMap::new()).await;
    println!("result : {}", result);
    assert_eq!(result, "test 123 test");

    let result2 = template_engine
        .parse("test !sub_start(asfdsafd 123123,asfasf,123123,12) test", &HashMap::new())
        .await;
    println!("result2 : {}", result2);
    assert_eq!(result2, "test asfdsafd 123 test");
}

#[tokio::test]
async fn test_parse_selected_text() {
    let template_engine = TemplateEngine::new();
    let mut context = HashMap::new();
    context.insert("selected_text".to_string(), "test".to_string());
    let result = template_engine.parse("test !selected_text test", &context).await;
    println!("result : {}", result);
    assert_eq!(result, "test test test");

    let result2 = template_engine.parse("test !s test", &context).await;
    println!("result2 : {}", result2);
    assert_eq!(result2, "test test test");
}

#[tokio::test]
async fn test_parse_mix() {
    let template_engine = TemplateEngine::new();
    let mut context = HashMap::new();
    context.insert("selected_text".to_string(), "test".to_string());
    let result = template_engine.parse("test!sub_start(!selected_text,2)test", &context).await;
    println!("result : {}", result);
    assert_eq!(result, "testtetest");

    let result2 = template_engine.parse("test!sub_start(!cd,4)test", &context).await;
    println!("result2 : {}", result2);
    assert_eq!(result2.contains(&Local::now().format("%Y").to_string()), true);

    let result3 = template_engine.parse("test!sub_start(!sub_start(!cd,4),2)test", &context).await;
    println!("result3 : {}", result3);
    assert_eq!("test20test", result3);
}

#[tokio::test]
async fn test_web_command() {
    let html_content = "<html><body><h1>Hello, World!</h1><p>This is a test.</p></body></html>";
    let mock = mock("GET", "/")
        .with_status(200)
        .with_header("content-type", "text/html")
        .with_body(html_content)
        .expect(3)
        .create();

    // 先确认mock server是否正常
    let client = reqwest::Client::new();
    match client.get(&mockito::server_url()).send().await {
        Ok(response) => {
            assert_eq!(response.status(), 200);
            assert_eq!(response.headers().get("content-type").unwrap(), "text/html");

            let body = response.text().await.unwrap();
            println!("test case body : {}", body);
            assert_eq!(body, html_content);
        }
        Err(err) => {
            panic!("Request failed: {}", err);
        }
    }

    let engine = TemplateEngine::new();
    let context = HashMap::new();

    // !web 会经过 extract_main_content 清理，只保留 body 内的主要内容
    let cleaned_content = "<h1>Hello, World!</h1><p>This is a test.</p>";
    let except_result =
        format!("<bangweb url=\"{}\">\n{}\n</bangweb>", &mockito::server_url(), cleaned_content);

    let result = engine.parse(&format!("!web({})", mockito::server_url()), &context).await;
    assert_eq!(result, except_result);

    let result = engine.parse(&format!("!w({})", mockito::server_url()), &context).await;
    assert_eq!(result, except_result);

    mock.assert();
}

#[tokio::test]
#[cfg(desktop)]
async fn test_web_command_rejects_untrusted_certificate() {
    use rustls::pki_types::PrivatePkcs8KeyDer;
    use tokio::time::{timeout, Duration};

    crate::ensure_rustls_crypto_provider();
    let identity = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
    let tls = rustls::ServerConfig::builder().with_no_client_auth().with_single_cert(
        vec![identity.cert.der().clone()],
        PrivatePkcs8KeyDer::from(identity.key_pair.serialize_der()).into(),
    ).unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(tls));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("https://{}/", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        acceptor.accept(socket).await.is_err()
    });
    timeout(Duration::from_secs(10), async {
        let result = TemplateEngine::new().parse(&format!("!web({url})"), &HashMap::new()).await;
        assert!(server.await.unwrap(), "web accepted the untrusted TLS certificate");
        assert!(result.starts_with("读取网页失败"), "{result}");
    }).await.unwrap();
}

#[tokio::test]
async fn test_web_to_markdown_command() {
    let html_content = "<html><body><h1>Hello, World!</h1><p>This is a test.</p></body></html>";
    let mock = mock("GET", "/")
        .with_status(200)
        .with_header("content-type", "text/html")
        .with_body(html_content)
        .expect(3)
        .create();

    // 先确认mock server是否正常
    let client = reqwest::Client::new();
    match client.get(&mockito::server_url()).send().await {
        Ok(response) => {
            assert_eq!(response.status(), 200);
            assert_eq!(response.headers().get("content-type").unwrap(), "text/html");

            let body = response.text().await.unwrap();
            println!("test case body : {}", body);
            assert_eq!(body, html_content);
        }
        Err(err) => {
            panic!("Request failed: {}", err);
        }
    }

    let engine = TemplateEngine::new();
    let context = HashMap::new();

    let except_result = format!(
        "<bangwebtomarkdown url=\"{}\">\n{}\n</bangwebtomarkdown>",
        &mockito::server_url(),
        "# Hello, World!\n\nThis is a test."
    );

    let result =
        engine.parse(&format!("!web_to_markdown({})", mockito::server_url()), &context).await;
    assert_eq!(result, except_result);

    let result = engine.parse(&format!("!wm({})", mockito::server_url()), &context).await;
    assert_eq!(result, except_result);

    mock.assert();
}

#[tokio::test]
async fn test_file_command() {
    // 创建临时文件用于测试
    let temp_dir = tempfile::tempdir().unwrap();
    let file_path = temp_dir.path().join("test.txt");
    let test_content = "Hello, World!\nThis is a test file.";

    std::fs::write(&file_path, test_content).unwrap();

    let engine = TemplateEngine::new();
    let context = HashMap::new();

    // 测试正常文件读取
    let result = engine.parse(&format!("!file({})", file_path.display()), &context).await;
    let expected =
        format!("<bangfile path=\"{}\">\n{}\n</bangfile>", file_path.display(), test_content);
    assert_eq!(result, expected);

    // 测试带引号的路径
    let result2 = engine.parse(&format!("!file(\"{}\")", file_path.display()), &context).await;
    assert_eq!(result2, expected);

    // 测试不存在的文件
    let result3 = engine.parse("!file(/nonexistent/path.txt)", &context).await;
    assert!(result3.contains("!file_error"));
}
