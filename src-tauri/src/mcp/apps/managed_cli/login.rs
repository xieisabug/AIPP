use super::{account, account_label, directory, folder, read, Account};
use base64::Engine;
use serde::Serialize;
use serde_json::Value;
use std::{collections::HashMap, path::Path, process::Stdio, sync::LazyLock, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    sync::Mutex,
};

static CODES: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(Default::default);
static SETUP: LazyLock<Mutex<HashMap<String, Setup>>> = LazyLock::new(Default::default);

#[derive(Clone, Default, Serialize)]
pub struct Setup {
    url: Option<String>,
    done: bool,
    error: Option<String>,
}

#[tauri::command]
pub async fn managed_cli_identity(
    app_handle: tauri::AppHandle,
    binding: String,
) -> Result<Account, String> {
    let record = read(&app_handle, &binding)?;
    let dir = folder(&app_handle, &binding)?;
    let mut identity = account(&record, &dir).await?;
    if identity.label.is_some() {
        return Ok(identity);
    }
    // Existing installations can predate the display-profile declaration.
    let profile = match &record.recipe.identity.profile {
        Some(profile) => Some(profile.clone()),
        None => directory::detail(&app_handle, &record.app_id, None).await?
            .connection.managed_cli.filter(|recipe| recipe.version == record.recipe.version)
            .and_then(|recipe| recipe.identity.profile),
    }.ok_or("未能读取账号名称，请重新读取账号资料")?;
    let details = record.run(&dir, &profile.argv).await?;
    let label = account_label(&details, &profile.labels, &identity.id)
        .ok_or("账号资料未返回昵称，请检查账号授权后重新读取")?;
    if account(&record, &dir).await?.id != identity.id {
        return Err("登录账号已切换，请重新读取账号资料".into());
    }
    identity.label = Some(label);
    Ok(identity)
}

#[derive(Serialize)]
pub struct Challenge {
    image: Option<String>,
    url: Option<String>,
    pending: bool,
    retry_after: u64,
}

fn url(value: &str) -> Result<String, String> {
    let parsed = reqwest::Url::parse(value).map_err(|_| "授权链接无效")?;
    if parsed.scheme() != "https"
        || parsed.host_str().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err("授权链接无效".into());
    }
    Ok(value.to_owned())
}

fn qr(path: &str, dir: &Path) -> Result<String, String> {
    let path = Path::new(path).canonicalize().map_err(|_| "授权二维码不存在")?;
    if ![dir.to_owned(), std::env::temp_dir()]
        .iter()
        .filter_map(|p| p.canonicalize().ok())
        .any(|p| path.starts_with(p))
        || std::fs::metadata(&path).map_err(|e| e.to_string())?.len() > 2 * 1024 * 1024
    {
        return Err("授权二维码路径或大小无效".into());
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err("CLI 没有返回 PNG 二维码".into());
    }
    Ok(format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes)))
}

#[tauri::command]
pub async fn managed_cli_login(
    app_handle: tauri::AppHandle,
    binding: String,
    complete: bool,
) -> Result<Challenge, String> {
    let rec = read(&app_handle, &binding)?;
    if let Some(reason) = &rec.recipe.platform()?.login_unavailable {
        return Err(reason.clone());
    }
    if rec.reuse {
        return Err("复用模式只读取已有登录，请在终端完成登录或选择单独安装".into());
    }
    let dir = folder(&app_handle, &binding)?;
    let login = &rec.recipe.login;
    let mut argv = if complete { login.complete.clone() } else { login.begin.clone() };
    for arg in &mut argv {
        if arg == "{code}" {
            *arg = CODES.lock().await.get(&binding).cloned().ok_or("请重新发起授权")?;
        }
    }
    let result = rec.run(&dir, &argv).await?;
    if let Some(code) = login.code.as_ref().and_then(|p| result.pointer(p)).and_then(Value::as_str)
    {
        CODES.lock().await.insert(binding.clone(), code.to_string());
    }
    let image = login
        .qr_path
        .as_ref()
        .and_then(|p| result.pointer(p))
        .and_then(Value::as_str)
        .map(|p| qr(p, &dir))
        .transpose();
    let link = login
        .url
        .as_ref()
        .and_then(|p| result.pointer(p))
        .and_then(Value::as_str)
        .map(url)
        .transpose();
    let (image, link) = match (image, link) {
        (Ok(Some(image)), _) => (Some(image), None),
        (_, Ok(Some(link))) => (None, Some(link)),
        (image, link) => (image?, link?),
    };
    let pending = login
        .pending
        .as_ref()
        .is_some_and(|(pointer, expected)| result.pointer(pointer) == Some(expected));
    if complete && !pending {
        CODES.lock().await.remove(&binding);
    }
    Ok(Challenge {
        image,
        url: link,
        pending,
        retry_after: login
            .retry_after
            .as_ref()
            .and_then(|p| result.pointer(p))
            .and_then(Value::as_u64)
            .unwrap_or(3)
            .clamp(1, 30),
    })
}

// Some CLIs print a verification link and continue waiting for the user in the same process.
#[tauri::command]
pub async fn managed_cli_setup(
    app_handle: tauri::AppHandle,
    binding: String,
) -> Result<(), String> {
    let rec = read(&app_handle, &binding)?;
    let argv = rec.recipe.login.setup.as_ref().ok_or("此应用无需初始化")?;
    if let Some(reason) = &rec.recipe.platform()?.login_unavailable {
        return Err(reason.clone());
    }
    if rec.reuse {
        return Err("不能修改终端使用的配置".into());
    }
    let mut jobs = SETUP.lock().await;
    if jobs.get(&binding).is_some_and(|s| !s.done) {
        return Ok(());
    }
    let dir = folder(&app_handle, &binding)?;
    let mut cmd = rec.command(&dir, argv)?;
    let mut child =
        cmd.stdout(Stdio::null()).stderr(Stdio::piped()).spawn().map_err(|e| e.to_string())?;
    let stderr = child.stderr.take().ok_or("无法读取初始化状态")?;
    jobs.insert(binding.clone(), Setup::default());
    tokio::spawn(async move {
        let result = tokio::time::timeout(Duration::from_secs(600), async {
            let mut lines = BufReader::new(stderr).lines();
            while let Some(line) = lines.next_line().await.map_err(|e| e.to_string())? {
                if let Ok(link) = url(line.trim()) {
                    if let Some(job) = SETUP.lock().await.get_mut(&binding) {
                        job.url = Some(link);
                    }
                }
            }
            if !child.wait().await.map_err(|e| e.to_string())?.success() {
                return Err("应用配置未完成，可重试".to_string());
            }
            Ok(())
        })
        .await
        .unwrap_or_else(|_| Err("应用配置已超时".into()));
        let result = result.and_then(|_| {
            std::fs::write(dir.join("setup-complete"), b"").map_err(|e| e.to_string())
        });
        if let Some(job) = SETUP.lock().await.get_mut(&binding) {
            job.done = true;
            job.error = result.err();
        }
    });
    Ok(())
}

#[tauri::command]
pub async fn managed_cli_setup_status(binding: String) -> Result<Setup, String> {
    SETUP.lock().await.get(&binding).cloned().ok_or_else(|| "请重新开始应用配置".into())
}
