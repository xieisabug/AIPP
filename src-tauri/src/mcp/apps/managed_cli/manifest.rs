use super::super::{bundles::safe_path, catalog::public_https};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub executable: String,
    pub version: String,
    pub platforms: BTreeMap<String, Platform>,
    #[serde(default)]
    pub platform_notes: BTreeMap<String, String>,
    pub environment_prefix: String,
    pub private_dirs: Vec<String>,
    pub login: Login,
    pub identity: Identity,
    #[serde(default)]
    pub result: ResultFormat,
    pub probe_tool: Option<String>,
    pub tools: Vec<Tool>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Platform {
    pub executable: Option<String>,
    pub login_unavailable: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub update_endpoints: BTreeMap<String, String>,
    pub archives: Vec<Archive>,
    pub binary_sha256: String,
    pub default_location: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Archive {
    pub url: String,
    pub sha256: String,
    pub binary: Option<String>,
    pub skills: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Login {
    pub begin: Vec<String>,
    pub complete: Vec<String>,
    pub qr_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub qr_hint: Option<String>,
    pub url: Option<String>,
    pub code: Option<String>,
    pub setup: Option<Vec<String>>,
    pub pending: Option<(String, Value)>,
    pub retry_after: Option<String>,
    pub instructions_url: Option<String>,
}

#[derive(Clone, Default, Debug, Serialize, Deserialize)]
pub struct ResultFormat {
    pub success: Option<String>,
    pub error_code: Option<String>,
    #[serde(default)]
    pub recovery: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Identity {
    pub argv: Vec<String>,
    pub ids: Vec<String>,
    pub labels: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<AccountProfile>,
    #[serde(default)]
    pub required: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AccountProfile {
    pub argv: Vec<String>,
    pub labels: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Tool {
    pub name: String,
    pub description: String,
    pub argv: Vec<String>,
    /// Runs without an application credential or user account.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub local: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<ToolOutput>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub parameters: BTreeMap<String, ToolParameter>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolOutput {
    Text,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolParameter {
    flag: String,
    description: String,
    #[serde(default)]
    digits_only: bool,
}

impl Tool {
    pub fn input_schema(&self) -> Value {
        let mut properties = serde_json::Map::new();
        for (name, param) in &self.parameters {
            let mut field = serde_json::json!({"type":"string","description":param.description,"minLength":1,"maxLength":256});
            if param.digits_only { field["pattern"] = "^[0-9]+$".into(); }
            properties.insert(name.clone(), field);
        }
        let mut schema = serde_json::json!({"type":"object","properties":properties,"additionalProperties":false});
        if !self.parameters.is_empty() {
            schema["required"] = serde_json::json!(self.parameters.keys().collect::<Vec<_>>());
        }
        schema
    }

    pub fn arguments(&self, args: &serde_json::Map<String, Value>) -> Result<Vec<String>, String> {
        if args.keys().any(|name| !self.parameters.contains_key(name)) {
            return Err("CLI 工具收到未声明的参数".into());
        }
        let mut argv = self.argv.clone();
        for (name, param) in &self.parameters {
            let value = args.get(name).and_then(Value::as_str).ok_or_else(|| format!("请填写 {name}"))?;
            if value.trim().is_empty() || value.chars().count() > 256 || value.chars().any(char::is_control)
                || (param.digits_only && !value.bytes().all(|b| b.is_ascii_digit())) {
                return Err(format!("{name} 的值无效"));
            }
            // Use one argv element so even a value starting with "--" stays a flag value.
            argv.push(format!("{}={value}", param.flag));
        }
        Ok(argv)
    }
}

fn digest(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

impl Manifest {
    pub fn validate(&self) -> Result<(), String> {
        safe_path(&self.executable)?;
        if self.executable.contains('/') || semver::Version::parse(&self.version).is_err() {
            return Err("CLI 文件名或版本无效".into());
        }
        if self.platforms.is_empty() || self.tools.is_empty() || self.identity.ids.is_empty() {
            return Err("CLI 缺少平台、账号检测或工具".into());
        }
        for spec in self.platforms.values() {
            if let Some(name) = &spec.executable {
                safe_path(name)?;
                if name.contains('/') {
                    return Err("CLI 文件名应只包含一段路径".into());
                }
            }
            for (key, url) in &spec.update_endpoints {
                if !key.starts_with(&self.environment_prefix)
                    || !matches!(
                        key.strip_prefix(&self.environment_prefix),
                        Some("VERSION_ENDPOINT" | "RELEASE_BASE_URL")
                    )
                {
                    return Err("CLI 版本地址变量无效".into());
                }
                public_https(url)?;
            }
            if !digest(&spec.binary_sha256)
                || spec.archives.iter().filter(|a| a.binary.is_some()).count() != 1
                || !spec.archives.iter().any(|a| a.skills.is_some())
            {
                return Err("CLI 平台缺少唯一的可执行文件或配套 Skills".into());
            }
            for archive in &spec.archives {
                public_https(&archive.url)?;
                if !digest(&archive.sha256) {
                    return Err("CLI 安装包摘要无效".into());
                }
                for path in archive.binary.iter().chain(&archive.skills) {
                    safe_path(path)?;
                }
            }
            if let Some(location) = &spec.default_location {
                safe_path(location)?;
            }
        }
        if self.environment_prefix.len() < 4 || !self.environment_prefix.ends_with('_') {
            return Err("CLI 环境变量前缀无效".into());
        }
        for key in &self.private_dirs {
            if !key.starts_with(&self.environment_prefix) {
                return Err("CLI 目录变量不属于此应用".into());
            }
            if !(key.ends_with("_AUTH_DIR") || key.ends_with("_CONFIG_DIR"))
                || !key.bytes().all(|b| b.is_ascii_uppercase() || b == b'_')
            {
                return Err("CLI 配置目录变量无效".into());
            }
        }
        let mut names = HashSet::new();
        if let Some(url) = &self.login.instructions_url {
            public_https(url)?;
        }
        for tool in &self.tools {
            let mut flags = HashSet::new();
            for (name, param) in &tool.parameters {
                let flag = param.flag.strip_prefix("--").unwrap_or("");
                if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                    || !flag.starts_with(|c: char| c.is_ascii_lowercase())
                    || !flag.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    || !flags.insert(flag) || param.description.trim().is_empty() {
                    return Err("CLI 工具参数定义无效".into());
                }
            }
            if tool.name.is_empty()
                || !names.insert(&tool.name)
                || !tool.name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            {
                return Err("CLI 工具名无效或重复".into());
            }
        }
        if self.probe_tool.as_ref().is_some_and(|name| !self.tools.iter().any(|t| &t.name == name && t.parameters.is_empty())) {
            return Err("连接验证必须引用无需参数的只读工具".into());
        }
        for argv in self
            .tools
            .iter()
            .map(|t| &t.argv)
            .chain([&self.identity.argv, &self.login.begin, &self.login.complete])
            .chain(&self.login.setup)
            .chain(self.identity.profile.iter().map(|p| &p.argv))
        {
            if argv.is_empty()
                || argv.iter().any(|s| s.is_empty() || s.chars().any(char::is_control))
            {
                return Err("CLI 命令参数无效".into());
            }
        }
        Ok(())
    }

    pub fn platform(&self) -> Result<&Platform, String> {
        self.for_target(std::env::consts::OS, super::platform::host_arch()?)
    }

    pub fn program_name(&self) -> Result<&str, String> {
        Ok(self.platform()?.executable.as_deref().unwrap_or(&self.executable))
    }

    pub fn for_target(&self, os: &str, arch: &str) -> Result<&Platform, String> {
        let target = format!("{os}-{arch}");
        self.platforms.get(&target).ok_or_else(|| {
            let reason = self
                .platform_notes
                .get(&target)
                .or_else(|| self.platform_notes.get(os))
                .map(String::as_str)
                .unwrap_or("当前系统没有经过验证的安装与授权方式。");
            format!("{target}：{reason}")
        })
    }
}
