use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

pub const CATALOG_URL: &str = "https://aipp-helper.xiejingyang.com/api/apps";
/// Older helpers ignore mcp_form. Keep the legacy switches together solely for that fallback.
pub(super) fn desktop_flags(url:&mut reqwest::Url) {
    url.query_pairs_mut().append_pair("local_mcp","1").append_pair("mcp_query","1")
        .append_pair("mcp_instance","1").append_pair("mcp_oauth_ext","1")
        .append_pair("mcp_ragflow","1").append_pair("mcp_form","2");
}

/// A confidential OAuth client's secret is used for the
/// token exchange/refresh/revoke and stored inside the encrypted OAuth credential.
pub const OAUTH_CLIENT_SECRET_FIELD: &str = "oauth_client_secret";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AppCatalog {
    pub schema_version: u32,
    pub version: String,
    pub apps: Vec<AppDefinition>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AppDefinition {
    pub id: String,
    pub version: String,
    pub name: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub tool_summaries: HashMap<String, String>,
    pub publisher: String,
    pub category: String,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub homepage: Option<String>,
    #[serde(default)]
    pub notice: String,
    pub platforms: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub form: Option<super::form::Form>,
    pub connection: ConnectionRecipe,
    #[serde(default)]
    pub fields: Vec<ConfigField>,
    #[serde(default)]
    pub skill_ids: Vec<String>,
    #[serde(default)]
    pub plugin_source: Option<super::bundles::PluginSource>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ConnectionRecipe {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_mcp: Option<super::local_mcp::Manifest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub managed_cli: Option<super::managed_cli::Manifest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_api: Option<super::declarative::HttpApi>,
    pub transport: String,
    pub url: String,
    pub auth: String,
    #[serde(default)]
    pub client_id: Option<String>,
    #[serde(default)]
    pub oauth_resource: Option<String>,
    #[serde(default)]
    pub scopes: Vec<String>,
    #[serde(default)]
    pub oauth_client_auth: Option<String>,
    #[serde(default)]
    pub oauth_redirect_uri: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ConfigField {
    pub key: String,
    pub label: String,
    pub kind: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub secret: bool,
    #[serde(default)]
    pub help: String,
    #[serde(default)]
    pub default: String,
    #[serde(default)]
    pub options: Vec<FieldOption>,
    #[serde(default)]
    pub visible_when: Option<FieldCondition>,
    /// A literal HTTP header name. Tokens are never substituted in arbitrary URLs or commands.
    #[serde(default)]
    pub header: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query_param: Option<String>,
    #[serde(default)]
    pub prefix: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FieldOption { pub label: String, pub value: String }

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FieldCondition { pub field: String, pub equals: String }

pub fn public_https(raw: &str) -> Result<reqwest::Url, String> {
    let url = reqwest::Url::parse(raw).map_err(|_| "服务地址格式无效".to_string())?;
    let host = url.host_str().ok_or("服务地址缺少主机")?.trim_end_matches('.');
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some()
        || url.fragment().is_some() || url.query().is_some() || host == "localhost"
        || host.ends_with(".localhost") || host.ends_with(".local")
        || host.parse::<std::net::IpAddr>().is_ok() || !host.contains('.') {
        return Err("应用目录端点必须为不含凭据、查询参数的公共 HTTPS 域名地址".into());
    }
    Ok(url)
}

#[derive(Deserialize)]
struct RawCatalog { schema_version: u32, version: String, apps: Vec<serde_json::Value> }

impl AppCatalog {
    /// Parse a published catalog entry by entry. Identity problems (empty/duplicate ids, the reserved
    /// `builtin:` namespace) still reject the whole catalog; an entry this client cannot use (new auth
    /// kind, field type or shape) is skipped and reported so older clients keep the rest of the catalog.
    pub fn parse_lenient(value: serde_json::Value) -> Result<(AppCatalog, Vec<String>), String> {
        let raw: RawCatalog = serde_json::from_value(value).map_err(|e| format!("应用目录格式无效或接口尚未发布：{e}"))?;
        if raw.schema_version != 1 { return Err(format!("应用目录协议 {} 不受支持，请升级客户端", raw.schema_version)); }
        if raw.apps.len() > 500 { return Err("应用目录条目超过上限".into()); }
        let mut ids = HashSet::new();
        let mut apps = Vec::new();
        let mut skipped = Vec::new();
        for entry in raw.apps {
            let id = entry["id"].as_str().unwrap_or_default().to_owned();
            if id.is_empty() || id.starts_with("builtin:") || !ids.insert(id.clone()) { return Err(format!("应用目录标识「{id}」为空、重复或占用内置命名空间")); }
            let label = entry["name"].as_str().filter(|n| !n.is_empty()).unwrap_or(&id).to_owned();
            match serde_json::from_value::<AppDefinition>(entry).map_err(|e| format!("条目格式不受支持：{e}")).and_then(|app| validate_app(&app).map(|_| app)) {
                Ok(app) => apps.push(app),
                Err(reason) => skipped.push(format!("{label}（{reason}）")),
            }
        }
        let catalog = AppCatalog { schema_version: 1, version: raw.version, apps };
        catalog.validate()?;
        Ok((catalog, skipped))
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.schema_version != 1 { return Err(format!("应用目录协议 {} 不受支持，请升级客户端", self.schema_version)); }
        if self.apps.len() > 500 { return Err("应用目录条目超过上限".into()); }
        let mut ids = HashSet::new();
        for app in &self.apps {
            if app.id.is_empty() || app.id.starts_with("builtin:") || !ids.insert(&app.id) { return Err("应用目录标识为空、重复或占用内置命名空间".into()); }
            validate_app(app)?;
        }
        Ok(())
    }
}

/// Everything about one entry except its identity, which is checked across the whole catalog.
pub fn validate_app(app: &AppDefinition) -> Result<(), String> {
    if let Some(form) = &app.form { form.validate(app)?; }
    validate_recipe(app)
}

pub(super) fn validate_recipe(app: &AppDefinition) -> Result<(), String> {
    if app.version.is_empty() || app.name.is_empty() { return Err("应用缺少名称或版本".into()); }
    if app.connection.transport == "local_mcp" {
        let spec = app.connection.local_mcp.as_ref().ok_or("缺少本机 MCP 安装声明")?;
        if app.connection.auth != "none" || (app.form.is_none() && !app.fields.is_empty()) || app.connection.http_api.is_some()
            || app.connection.managed_cli.is_some() || app.version != spec.version {
            return Err("本机 MCP 声明不一致".into());
        }
        public_https(&app.connection.url)?;
        return spec.validate();
    }
    if app.connection.local_mcp.is_some() { return Err("应用连接方式与本机 MCP 声明不符".into()); }
    if app.connection.transport == "managed_cli" {
        let recipe = app.connection.managed_cli.as_ref().ok_or("缺少 CLI 应用清单")?;
        if recipe.version != app.version || app.connection.auth != "none" || !app.fields.is_empty() || app.connection.http_api.is_some() {
            return Err("CLI 应用定义不一致".into());
        }
        public_https(&app.connection.url)?;
        return recipe.validate();
    }
    if app.connection.managed_cli.is_some() { return Err("应用连接方式与 CLI 清单不符".into()); }
    if !matches!(app.connection.transport.as_str(), "http" | "http_api") || !["none", "fields", "oauth"].contains(&app.connection.auth.as_str()) {
        return Err(format!("{} 的连接方式不受当前客户端支持", app.name));
    }
    public_https(&app.connection.url)?;
    match (&app.connection.http_api, app.connection.transport.as_str()) {
        (Some(api), "http_api") if app.connection.auth == "fields" => api.validate(app)?,
        (None, "http") => (),
        _ => return Err("应用接口声明与连接方式不匹配".into()),
    }
    if let Some(method)=&app.connection.oauth_client_auth {
        if !["none","client_secret_post","client_secret_basic","dcr_client_secret_post"].contains(&method.as_str()) {return Err("不支持的 OAuth 客户端认证方式".into());}
    }
    if let Some(uri)=&app.connection.oauth_redirect_uri { super::oauth::redirect_target(uri)?; }
    if let Some(resource) = &app.connection.oauth_resource {
        let resource = public_https(resource)?;
        if resource.origin() != public_https(&app.connection.url)?.origin() { return Err("OAuth resource 必须与 MCP 服务同源".into()); }
    }
    let confidential = app.connection.auth == "oauth" && matches!(
        app.connection.oauth_client_auth.as_deref(), Some("client_secret_post" | "client_secret_basic")
    );
    if app.form.is_some() && confidential && (!app.fields.iter().any(|f|f.key==OAUTH_CLIENT_SECRET_FIELD)
        || (app.connection.client_id.is_none() && !app.fields.iter().any(|f|f.key=="oauth_client_id"))) {
        return Err("OAuth 客户端缺少 ID 或密钥字段".into());
    }
    if app.connection.oauth_client_auth.as_deref() == Some("dcr_client_secret_post")
        && (app.connection.auth != "oauth" || app.connection.client_id.is_some() || !app.fields.is_empty())
    {
        return Err("动态注册不能预设客户端凭据".into());
    }
    let mut keys = HashSet::new();
    let mut query_names = HashSet::new();
    let mut instance_field = false;
    for f in &app.fields {
        if !keys.insert(&f.key) || f.key.is_empty() || (app.form.is_none() && !["text", "password", "select", "boolean", "number", "n8n_url", "metabase_url", "ragflow_url"].contains(&f.kind.as_str())) {
            return Err(format!("{} 的配置字段无效", app.name));
        }
        if f.key == "oauth_client_id" && (!confidential || f.kind != "text" || !f.required
            || f.secret || f.header.is_some() || f.visible_when.is_some() || app.connection.client_id.is_some())
        {
            return Err("自备 OAuth 客户端 ID 必须单独填写".into());
        }
        if f.is_instance_url() {
            let valid_auth = if f.kind == "metabase_url" {
                app.connection.auth == "oauth" && app.fields.len() == 1
                    && app.connection.client_id.is_none() && app.connection.oauth_resource.is_none()
                    && app.connection.oauth_client_auth.is_none()
            } else {
                app.connection.auth == "fields"
            };
            if instance_field || app.connection.transport != "http" || !valid_auth
                || !f.required || f.secret || f.header.is_some() || f.query_param.is_some()
                || !f.default.is_empty() || f.visible_when.is_some() || !f.prefix.is_empty()
            {
                return Err("实例地址必须为唯一、必填、无默认值的独立 MCP 地址字段".into());
            }
            instance_field = true;
        }
        if f.secret && !f.default.is_empty() { return Err("秘密字段不允许提供默认值".into()); }
        if f.kind == "password" && !f.secret { return Err("密码字段必须声明为秘密".into()); }
        if let Some(name) = &f.query_param {
            if app.connection.transport != "http" || app.connection.auth != "fields"
                || f.header.is_some() || !f.prefix.is_empty()
                || (app.form.is_none() && (!f.secret || !matches!(f.kind.as_str(), "password" | "text"))) {
                return Err("查询参数需要远程 MCP 字段认证，不能同时设置请求头或前缀".into());
            }
            if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'~'))
                || !query_names.insert(name) {
                return Err("应用凭据查询参数名无效或重复".into());
            }
        }
        if f.secret && f.header.is_none() && f.query_param.is_none() && !(confidential && f.key == OAUTH_CLIENT_SECRET_FIELD) {
            return Err(format!("{} 的秘密字段 {} 必须绑定请求头或查询参数", app.name, f.key));
        }
        if let Some(h) = &f.header {
            let lower = h.to_ascii_lowercase();
            if reqwest::header::HeaderName::from_bytes(h.as_bytes()).is_err()
                || ["host", "cookie", "connection", "content-length", "transfer-encoding", "proxy-authorization", "x-aipp-credential-ref"].contains(&lower.as_str()) {
                return Err("应用包含不允许覆盖的 HTTP 请求头".into());
            }
            if lower == "authorization" && !f.secret { return Err("认证字段必须声明为秘密".into()); }
        }
    }
    for f in &app.fields {
        if f.visible_when.as_ref().is_some_and(|c| !keys.contains(&c.field) || c.field == f.key) { return Err("配置字段条件引用无效".into()); }
    }
    Ok(())
}

impl ConfigField {
    fn is_instance_url(&self) -> bool {
        matches!(self.kind.as_str(), "n8n_url" | "metabase_url" | "ragflow_url")
    }
}

impl AppDefinition {
    /// Bind the exact user-supplied endpoint before creating the credential and installation snapshot.
    pub fn bind_instance(&mut self, values: &HashMap<String, String>) -> Result<(), String> {
        if let Some(form) = &self.form {
            let destination = form.destination(self, values)?;
            self.connection.url = destination;
            return validate_app(self);
        }
        let Some(field) = self.fields.iter().find(|field| field.is_instance_url()) else {
            return Ok(());
        };
        validate_app(self)?;
        let raw = values.get(&field.key).ok_or("请填写实例 MCP 地址")?.trim();
        if raw.len() > 2048 || raw.contains(['\\', '@', '%']) || raw.chars().any(char::is_whitespace) {
            return Err("请使用不含凭据或转义字符的实例 HTTPS 地址".into());
        }
        let url = public_https(raw)?;
        let host = url.domain().ok_or("请使用实例的公共域名")?.trim_end_matches('.');
        if host.ends_with(".invalid") || host.ends_with(".internal") {
            return Err("请使用实例的公共域名".into());
        }
        let path = url.path().trim_end_matches('/');
        let (service, suffix) = match field.kind.as_str() {
            "metabase_url" => ("Metabase", "/api/metabase-mcp"),
            "ragflow_url" => ("RAGFlow", "/api/v1/mcp"),
            "n8n_url" => ("n8n", "/mcp-server/http"),
            _ => return Err("不支持的实例地址类型".into()),
        };
        if !path.ends_with(suffix) {
            return Err(format!("请填写以 {suffix} 结尾的完整 {service} MCP 地址"));
        }
        self.connection.url = url.to_string();
        Ok(())
    }

    /// Header names (lower-case) whose values are credentials. Authorization is always secret.
    pub fn secret_headers(&self) -> HashSet<String> {
        self.fields.iter().filter(|f| f.secret).filter_map(|f| f.header.as_ref().map(|h| h.to_ascii_lowercase()))
            .chain(std::iter::once("authorization".to_string())).collect()
    }

    pub fn configuration(&self, values: &HashMap<String, String>) -> Result<(HashMap<String, String>, super::credentials::HttpBindings), String> {
        if self.form.is_some() { validate_app(self)?; }
        let mut config = HashMap::new();
        let mut bindings = super::credentials::HttpBindings::default();
        for f in &self.fields {
            if let Some(c) = &f.visible_when {
                let parent = self.fields.iter().find(|v| v.key == c.field).map(|f| super::form::value(f, values)).unwrap_or_default();
                if parent.trim() != c.equals { continue; }
            }
            let value = super::form::value(f, values);
            if let Some(form) = &self.form {
                form.check_value(f, value)?;
                if self.connection.transport == "local_mcp" && f.secret && !value.is_empty() {
                    bindings.headers.insert(f.key.clone(), value.to_owned());
                }
            }
            if value.len() > 8192 || (f.required && value.is_empty()) { return Err(format!("请检查 {}", f.label)); }
            if !value.is_empty() && ((f.kind == "select" && !f.options.iter().any(|o| o.value == value))
                || (f.kind == "number" && value.parse::<f64>().map_or(true, |v| !v.is_finite()))
                || (f.kind == "boolean" && !["true", "false"].contains(&value))) { return Err(format!("{} 的值无效", f.label)); }
            if !f.secret { config.insert(f.key.clone(), value.to_string()); }
            if let Some(h) = &f.header {
                if !value.is_empty() {
                    let value = format!("{}{value}", f.prefix);
                    reqwest::header::HeaderValue::from_str(&value).map_err(|_| format!("{} 包含无效字符", f.label))?;
                    bindings.headers.insert(h.to_ascii_lowercase(), value);
                }
            } else if let Some(name) = &f.query_param {
                if !value.is_empty() { bindings.query.insert(name.clone(), value.to_owned()); }
            }
        }
        Ok((config, bindings))
    }
}
