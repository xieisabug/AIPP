//! The directory describes input and bindings. Only this client resolves destinations and secrets.
use super::catalog::{self, AppDefinition, ConfigField, ConnectionRecipe};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Form {
    version: u32,
    endpoint: Endpoint,
    #[serde(default)]
    rules: BTreeMap<String, Rule>,
    #[serde(default)]
    pub(super) method: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    alternatives: Vec<Method>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Method {
    method: String,
    label: String,
    connection: ConnectionRecipe,
    fields: Vec<ConfigField>,
    #[serde(default)]
    rules: BTreeMap<String, Rule>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Endpoint {
    Fixed,
    Full {
        field: String,
        #[serde(default)]
        suffix: String,
    },
    Base {
        field: String,
        suffix: String,
    },
    Template {
        field: String,
        template: String,
    },
    Region {
        field: String,
        choices: BTreeMap<String, String>,
    },
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
struct Rule {
    placeholder: String,
    help_url: String,
    min_length: Option<usize>,
    max_length: Option<usize>,
    min: Option<f64>,
    max: Option<f64>,
    pattern: Option<String>,
    env: Option<String>,
    argument: Option<String>,
}

pub fn value<'a>(f: &'a ConfigField, values: &'a HashMap<String, String>) -> &'a str {
    let raw = values.get(&f.key).unwrap_or(&f.default).trim();
    if raw.is_empty() && f.kind == "boolean" {
        "false"
    } else {
        raw
    }
}

fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 64
        && !matches!(key, "confirmation" | "__proto__" | "constructor" | "prototype")
        && key.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn endpoint_url(raw: &str) -> Result<reqwest::Url, String> {
    if raw.len() > 2048
        || !raw.starts_with("https://")
        || raw.contains(['\\', '@', '%', '{', '}'])
        || raw.chars().any(|c| c.is_whitespace() || c.is_control())
        || raw.split('/').any(|part| matches!(part, "." | ".."))
    {
        return Err("请填写不含凭据、转义字符或相对路径的 HTTPS 地址".into());
    }
    let url = catalog::public_https(raw)?;
    let host = url.domain().ok_or("需要公共域名")?.trim_end_matches('.');
    if host.ends_with(".invalid") || host.ends_with(".internal") || host.split('.').any(|s| !slug(s)) {
        return Err("请使用服务的公共域名".into());
    }
    Ok(url)
}

fn slug(input: &str) -> bool {
    (1..=63).contains(&input.len())
        && !input.starts_with('-')
        && !input.ends_with('-')
        && input.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
}

fn pattern(s: &str) -> Result<regex::Regex, String> {
    if s.len() > 256 {
        return Err("字段格式规则过长".into());
    }
    regex::RegexBuilder::new(&format!(r"\A(?:{s})\z"))
        .size_limit(256 * 1024)
        .build()
        .map_err(|_| "字段格式规则无效".into())
}

impl Form {
    pub fn validate(&self, app: &AppDefinition) -> Result<(), String> {
        if self.version != 2 || !matches!(app.connection.transport.as_str(), "http" | "local_mcp") {
            return Err("当前客户端不支持此连接表单，请升级 AIPP".into());
        }
        self.validate_fields(app)?;
        if self.alternatives.is_empty() {
            return Ok(());
        }
        if app.connection.transport != "http"
            || self.alternatives.len() > 7
            || !valid_key(&self.method)
            || self.label.is_empty()
        {
            return Err("认证选项无效".into());
        }
        let mut methods = HashSet::from([&self.method]);
        for choice in &self.alternatives {
            if !valid_key(&choice.method)
                || !methods.insert(&choice.method)
                || choice.label.is_empty()
                || choice.connection.transport != "http"
            {
                return Err("认证选项重复或无效".into());
            }
            let mut variant = app.clone();
            select(&mut variant, &choice.method)?;
            variant.form.as_ref().unwrap().validate_fields(&variant)?;
            catalog::validate_recipe(&variant)?;
        }
        Ok(())
    }

    fn validate_fields(&self, app: &AppDefinition) -> Result<(), String> {
        let local = app.connection.transport == "local_mcp";
        if app.fields.len() > 48 || self.rules.keys().any(|k| !app.fields.iter().any(|f| &f.key == k)) {
            return Err("表单字段过多或规则引用了未知字段".into());
        }
        let mut keys = HashSet::new();
        let mut targets = HashSet::new();
        for f in &app.fields {
            if !valid_key(&f.key)
                || !keys.insert(&f.key)
                || f.label.trim().is_empty()
                || !matches!(
                    f.kind.as_str(),
                    "text" | "url" | "password" | "number" | "boolean" | "select" | "multiselect" | "textarea"
                )
                || (f.secret && (!matches!(f.kind.as_str(), "password" | "text") || !f.default.is_empty()))
                || (f.kind == "password" && !f.secret)
            {
                return Err("不支持的字段类型、名称或秘密默认值".into());
            }
            if let Some(c) = &f.visible_when {
                if !app
                    .fields
                    .iter()
                    .any(|p| p.key == c.field && !p.secret && p.visible_when.is_none() && p.key != f.key)
                {
                    return Err("显示条件只能引用无条件显示的普通字段".into());
                }
            }
            let mut options = HashSet::new();
            if matches!(f.kind.as_str(), "select" | "multiselect")
                && (f.options.is_empty()
                    || f.options.iter().any(|o| {
                        o.value.trim().is_empty()
                            || o.value.contains(',')
                            || o.value.trim() != o.value
                            || !options.insert(&o.value)
                    }))
            {
                return Err("选项不能为空、重复或包含逗号".into());
            }
            let rule = self.rules.get(&f.key).cloned().unwrap_or_default();
            if !rule.help_url.is_empty() {
                catalog::public_https(&rule.help_url)?;
            }
            if let Some(s) = &rule.pattern {
                pattern(s)?;
            }
            if rule.min.zip(rule.max).is_some_and(|(a, b)| a > b)
                || rule.min_length.zip(rule.max_length).is_some_and(|(a, b)| a > b)
                || (f.kind != "number" && (rule.min.is_some() || rule.max.is_some()))
            {
                return Err("字段范围无效".into());
            }
            if !f.default.is_empty() {
                self.check_value(f, &f.default)?;
            }
            if !local && f.secret && app.connection.auth == "none" {
                return Err("声明了密钥的远程 MCP 必须指定认证方式".into());
            }
            if local {
                if f.header.is_some() || f.query_param.is_some() || !f.prefix.is_empty() {
                    return Err("本机 MCP 不接受 HTTP 绑定".into());
                }
                let target = match (&rule.env, &rule.argument) {
                    (Some(k), None)
                        if k.starts_with("MCP_")
                            && valid_key(k)
                            && k.bytes().all(|c| c.is_ascii_uppercase() || c == b'_' || c.is_ascii_digit()) =>
                    {
                        k
                    }
                    (None, Some(k))
                        if !f.secret && valid_key(k) && k.starts_with(|c: char| c.is_ascii_alphabetic()) =>
                    {
                        k
                    }
                    _ => return Err("本机字段只允许绑定 MCP_ 环境变量或非秘密命名参数".into()),
                };
                if !targets.insert(target.to_owned()) {
                    return Err("本机字段绑定重复".into());
                }
            } else if rule.env.is_some() || rule.argument.is_some() || (!f.prefix.is_empty() && f.header.is_none())
            {
                return Err("远程 MCP 字段绑定无效".into());
            }
            if let Some(header) = &f.header {
                let name = header.to_ascii_lowercase();
                if (name == "authorization" && app.connection.auth != "fields") || !targets.insert(name) {
                    return Err("认证或请求头绑定冲突".into());
                }
            }
            if f.key == catalog::OAUTH_CLIENT_SECRET_FIELD
                && (local
                    || app.connection.auth != "oauth"
                    || !f.required
                    || !f.secret
                    || f.visible_when.is_some()
                    || f.header.is_some()
                    || f.query_param.is_some()
                    || !matches!(
                        app.connection.oauth_client_auth.as_deref(),
                        Some("client_secret_post" | "client_secret_basic")
                    ))
            {
                return Err("OAuth 客户端密钥必须独立绑定".into());
            }
        }
        let (key, kind) = match &self.endpoint {
            Endpoint::Fixed => {
                if local {
                    let manifest = app.connection.local_mcp.as_ref().ok_or("缺少本机安装声明")?;
                    if app.connection.url != format!("https://registry.npmjs.org/{}", manifest.package) {
                        return Err("本机程序地址和 npm 包名不一致".into());
                    }
                } else {
                    endpoint_url(&app.connection.url)?;
                }
                return Ok(());
            }
            Endpoint::Base { field, suffix } | Endpoint::Full { field, suffix } => {
                if !(suffix.is_empty() && matches!(self.endpoint, Endpoint::Full { .. }))
                    && (!suffix.starts_with('/')
                        || suffix.ends_with('/')
                        || suffix.split('/').skip(1).any(|s| {
                            s.is_empty()
                                || s == "."
                                || s == ".."
                                || !s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
                        }))
                {
                    return Err("MCP 路径后缀无效".into());
                }
                (field, "url")
            }
            Endpoint::Template { field, template } => {
                let (left, right) = template.split_once("{value}").ok_or("地址模板缺少变量")?;
                if !(left == "https://" && right.starts_with('.')
                    || left.starts_with("https://")
                        && left[8..].contains('/')
                        && left.ends_with('/')
                        && (right.is_empty() || right.starts_with('/')))
                {
                    return Err("模板仅允许单个子域名或完整路径段".into());
                }
                endpoint_url(&template.replacen("{value}", "tenant", 1))?;
                (field, "text")
            }
            Endpoint::Region { field, choices } => {
                for url in choices.values() {
                    endpoint_url(url)?;
                }
                if !app.fields.iter().any(|f| {
                    &f.key == field
                        && f.options.len() == choices.len()
                        && f.options.iter().all(|o| choices.contains_key(&o.value))
                }) {
                    return Err("区域选项与目标不匹配".into());
                }
                (field, "select")
            }
        };
        if local
            || !app.fields.iter().any(|f| {
                &f.key == key
                    && f.kind == kind
                    && f.required
                    && !f.secret
                    && f.visible_when.is_none()
                    && f.header.is_none()
                    && f.query_param.is_none()
                    && (kind == "select" || f.default.is_empty())
            })
        {
            return Err("服务目标必须绑定独立的必填普通字段".into());
        }
        Ok(())
    }

    pub fn check_value(&self, f: &ConfigField, input: &str) -> Result<(), String> {
        if input.is_empty() {
            return Ok(());
        }
        let invalid = || format!("请检查「{}」的格式或范围", f.label);
        if input.contains('\0') || input.len() > 8192 {
            return Err(invalid());
        }
        let rule = self.rules.get(&f.key);
        match f.kind.as_str() {
            "url" => {
                endpoint_url(input)?;
            }
            "number" => {
                let n = input.parse::<f64>().map_err(|_| invalid())?;
                if !n.is_finite()
                    || rule.is_some_and(|r| r.min.is_some_and(|v| n < v) || r.max.is_some_and(|v| n > v))
                {
                    return Err(invalid());
                }
            }
            "select" | "multiselect" => {
                let mut used = HashSet::new();
                if input.split(',').any(|k| !used.insert(k) || !f.options.iter().any(|o| o.value == k))
                    || (f.kind == "select" && used.len() != 1)
                {
                    return Err(invalid());
                }
            }
            "boolean" if !matches!(input, "true" | "false") => return Err(invalid()),
            _ => (),
        }
        if let Some(r) = rule {
            let len = input.chars().count();
            if r.min_length.is_some_and(|v| len < v) || r.max_length.is_some_and(|v| len > v) {
                return Err(invalid());
            }
            if let Some(s) = &r.pattern {
                if !pattern(s)?.is_match(input) {
                    return Err(invalid());
                }
            }
        }
        Ok(())
    }

    pub fn destination(&self, app: &AppDefinition, values: &HashMap<String, String>) -> Result<String, String> {
        self.validate_fields(app)?;
        let get =
            |key: &str| app.fields.iter().find(|f| f.key == key).map(|f| value(f, values)).ok_or("缺少目标字段");
        let url = match &self.endpoint {
            Endpoint::Fixed => return Ok(app.connection.url.clone()),
            Endpoint::Full { field, suffix } | Endpoint::Base { field, suffix } => {
                let mut url = endpoint_url(get(field)?)?;
                let path = url.path().trim_end_matches('/');
                if !path.ends_with(suffix) {
                    if matches!(self.endpoint, Endpoint::Full { .. }) {
                        return Err(format!("请填写以 {suffix} 结尾的 MCP 地址"));
                    }
                    url.set_path(&format!("{path}{suffix}"));
                }
                url
            }
            Endpoint::Template { field, template } => {
                let v = get(field)?;
                if !slug(v) {
                    return Err("租户标识只能使用字母、数字和中间的连字符".into());
                }
                endpoint_url(&template.replace("{value}", v))?
            }
            Endpoint::Region { field, choices } => endpoint_url(choices.get(get(field)?).ok_or("请选择区域")?)?,
        };
        Ok(url.to_string())
    }

    pub fn apply_local(&self, command: &mut tokio::process::Command, config: &HashMap<String, String>) {
        for (key, rule) in &self.rules {
            // A hidden or empty binding must never inherit an old token from the parent.
            if let Some(env) = &rule.env {
                command.env_remove(env);
            }
            let Some(value) = config.get(key).filter(|v| !v.is_empty()) else {
                continue;
            };
            if let Some(env) = &rule.env {
                command.env(env, value);
            }
            if let Some(arg) = &rule.argument {
                command.arg(format!("--{arg}={value}"));
            }
        }
    }
}

/// Keep all methods in the snapshot, with only the chosen one active.
fn select(app: &mut AppDefinition, method: &str) -> Result<(), String> {
    let form = app.form.as_mut().ok_or("缺少表单")?;
    if form.method == method {
        return Ok(());
    }
    let other = form.alternatives.iter_mut().find(|m| m.method == method).ok_or("认证方式已变更")?;
    std::mem::swap(&mut form.method, &mut other.method);
    std::mem::swap(&mut form.label, &mut other.label);
    std::mem::swap(&mut form.rules, &mut other.rules);
    std::mem::swap(&mut app.connection, &mut other.connection);
    std::mem::swap(&mut app.fields, &mut other.fields);
    Ok(())
}

pub(super) fn confirm(app: &mut AppDefinition, req: &super::ConnectRequest) -> Result<(), String> {
    if app.form.is_none() && req.expected.is_none() {
        return Ok(());
    }
    if app.form.is_none() {
        return Err("连接协议已变化，请重新打开详情".into());
    }
    catalog::validate_app(app)?;
    let expected =
        serde_json::json!({"version":app.version,"connection":app.connection,"fields":app.fields,"form":app.form});
    // JSON.stringify emits integral f64 range limits as integers. Normalize that wire difference.
    let mut submitted = req.expected.clone().ok_or("请重新打开连接表单")?;
    let wire = submitted.get_mut("form").ok_or("连接表单已变化，请重新确认")?.take();
    let submitted_form: Form = serde_json::from_value(wire).map_err(|_| "连接表单已变化，请重新确认")?;
    submitted["form"] = serde_json::to_value(submitted_form).map_err(|_| "连接表单无效")?;
    if submitted != expected || app.id != req.app_id {
        return Err("连接表单已更新，请重新打开详情确认".into());
    }
    select(app, req.method.as_deref().unwrap_or_default())?;
    app.bind_instance(&req.values)?;
    if req.http_destination.as_ref() != Some(&app.connection.url) {
        return Err("连接目标已变化，请重新确认".into());
    }
    Ok(())
}

#[cfg(test)]
#[path = "form_tests.rs"]
mod tests;
