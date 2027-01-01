use super::manifest::{Archive, Manifest};
use crate::mcp::apps::bundles::safe_path;
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs,
    io::{Cursor, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

const MAX_BYTES: usize = 160 * 1024 * 1024;

pub fn hash(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

pub fn file_hash(path: &Path) -> Result<String, String> {
    let mut file = fs::File::open(path).map_err(|e| format!("无法读取 CLI：{e}"))?;
    let mut hash = Sha256::new();
    std::io::copy(&mut file, &mut hash).map_err(|e| e.to_string())?;
    Ok(hex::encode(hash.finalize()))
}

/// Match the native executable header independently of its file name and digest.
pub fn verify_binary(path: &Path, os: &str, arch: &str, digest: &str) -> Result<(), String> {
    let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
    let mut header = [0u8; 64];
    file.read_exact(&mut header).map_err(|_| "CLI 可执行文件损坏")?;
    let compatible = match os {
        "windows" if &header[..2] == b"MZ" => {
            let offset = u32::from_le_bytes(header[60..64].try_into().unwrap());
            file.seek(SeekFrom::Start(offset.into())).map_err(|e| e.to_string())?;
            let mut pe = [0u8; 6];
            file.read_exact(&mut pe).map_err(|_| "CLI 可执行文件头损坏")?;
            &pe[..4] == b"PE\0\0"
                && matches!(
                    (arch, u16::from_le_bytes([pe[4], pe[5]])),
                    ("x86_64", 0x8664) | ("aarch64", 0xaa64)
                )
        }
        "linux" if &header[..7] == b"\x7fELF\x02\x01\x01" => {
            matches!(u16::from_le_bytes([header[16], header[17]]), 2 | 3)
                && matches!(
                    (arch, u16::from_le_bytes([header[18], header[19]])),
                    ("x86_64", 62) | ("aarch64", 183) | ("riscv64", 243)
                )
        }
        "macos" if header[..4] == [0xcf, 0xfa, 0xed, 0xfe] => {
            u32::from_le_bytes(header[12..16].try_into().unwrap()) == 2
                && matches!(
                    (arch, u32::from_le_bytes(header[4..8].try_into().unwrap())),
                    ("x86_64", 0x01000007) | ("aarch64", 0x0100000c)
                )
        }
        _ => false,
    };
    if !compatible {
        return Err(format!("CLI 可执行文件与本机 {os}-{arch} 架构不匹配"));
    }
    if file_hash(path)? != digest {
        return Err("CLI 与已审核版本的摘要不一致".into());
    }
    Ok(())
}

pub fn verify_host_binary(path: &Path, manifest: &Manifest) -> Result<(), String> {
    verify_binary(
        path,
        std::env::consts::OS,
        super::platform::host_arch()?,
        &manifest.platform()?.binary_sha256,
    )
}

pub fn candidates(manifest: &Manifest) -> Vec<PathBuf> {
    let Ok(platform) = manifest.platform() else {
        return Vec::new();
    };
    let name = platform.executable.as_deref().unwrap_or(&manifest.executable);
    let default = platform.default_location.as_deref().and_then(|location| {
        let (root, subdir) = location.split_once('/')?;
        let key = match root {
            "home" => "HOME",
            "local_app_data" => "LOCALAPPDATA",
            "roaming_app_data" => "APPDATA",
            _ => return None,
        };
        std::env::var_os(key).map(|root| PathBuf::from(root).join(subdir).join(name))
    });
    which::which(name).ok().into_iter().chain(default).filter(|p| p.is_file()).collect()
}

pub fn existing(manifest: &Manifest) -> Option<PathBuf> {
    candidates(manifest).into_iter().find(|p| verify_host_binary(p, manifest).is_ok())
}

fn unpack(
    recipe: &Archive,
    binary_name: Option<&str>,
    bytes: &[u8],
    root: &Path,
    seen: &mut HashSet<String>,
    total: &mut usize,
) -> Result<(), String> {
    if hash(bytes) != recipe.sha256 {
        return Err("安装包 SHA-256 校验失败".into());
    }
    let prefix = recipe.skills.as_ref().map(|s| format!("{s}/"));
    let mut extract =
        |name: &str, regular: bool, size: u64, entry: &mut dyn Read| -> Result<(), String> {
            let relative = if recipe.binary.as_deref() == Some(name) {
                let Some(name) = binary_name else { return Ok(()) };
                format!("bin/{name}")
            } else if let Some(path) = prefix.as_ref().and_then(|p| name.strip_prefix(p.as_str())) {
                format!("skills/{}", safe_path(path)?)
            } else {
                return Ok(());
            };
            if !regular || !seen.insert(relative.to_lowercase()) {
                return Err("安装包包含符号链接或重复的目标文件".into());
            }
            let size = usize::try_from(size).map_err(|_| "文件过大")?;
            *total = total.checked_add(size).filter(|n| *n <= MAX_BYTES).ok_or("解压后内容过大")?;
            let target = root.join(relative);
            fs::create_dir_all(target.parent().unwrap()).map_err(|e| e.to_string())?;
            let mut out = fs::File::create_new(target).map_err(|e| e.to_string())?;
            if std::io::copy(&mut entry.take(size as u64 + 1), &mut out)
                .map_err(|e| e.to_string())?
                != size as u64
            {
                return Err("安装包条目长度不符".into());
            }
            Ok(())
        };
    if recipe.url.ends_with(".tar.gz") {
        let stream = flate2::read::GzDecoder::new(bytes).take((MAX_BYTES * 2) as u64);
        let mut tar = tar::Archive::new(stream);
        for (i, item) in tar.entries().map_err(|e| e.to_string())?.enumerate() {
            if i >= 30000 {
                return Err("安装包条目过多".into());
            }
            let mut entry = item.map_err(|e| e.to_string())?;
            let kind = entry.header().entry_type();
            if kind.is_dir() {
                continue;
            }
            let name =
                String::from_utf8(entry.path_bytes().into_owned()).map_err(|_| "归档路径无效")?;
            extract(&name, kind.is_file(), entry.size(), &mut entry)?;
        }
    } else {
        let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| e.to_string())?;
        if zip.len() > 30000 {
            return Err("安装包条目过多".into());
        }
        for i in 0..zip.len() {
            let mut entry = zip.by_index(i).map_err(|e| e.to_string())?;
            if entry.is_dir() {
                continue;
            }
            let regular = entry.unix_mode().is_none_or(|m| matches!(m & 0o170000, 0 | 0o100000));
            let name = entry.name().map_err(|e| e.to_string())?.into_owned();
            extract(&name, regular, entry.size(), &mut entry)?;
        }
    }
    Ok(())
}

pub async fn package(
    root: &Path,
    recipe: &Manifest,
    external: Option<&Path>,
) -> Result<PathBuf, String> {
    let platform = recipe.platform()?;
    let name = recipe.program_name()?;
    let reuse = external.is_some();
    let fingerprint = hash(
        &serde_json::to_vec(&(
            recipe,
            platform.binary_sha256.as_str(),
            std::env::consts::OS,
            super::platform::host_arch()?,
            external,
        ))
        .map_err(|e| e.to_string())?,
    );
    let packages = root.join("packages");
    let target = packages.join(fingerprint);
    if target.exists() {
        if !reuse {
            verify_host_binary(&target.join("bin").join(name), recipe)?;
        }
        if !fs::read_dir(target.join("skills"))
            .into_iter()
            .flatten()
            .flatten()
            .any(|entry| entry.path().join("SKILL.md").is_file())
        {
            return Err("已安装的配套 Skills 缺失，请检查应用数据目录".into());
        }
        return Ok(target);
    }
    fs::create_dir_all(&packages).map_err(|e| e.to_string())?;
    let stage = tempfile::tempdir_in(&packages).map_err(|e| e.to_string())?;
    let client = reqwest::Client::builder()
        .https_only(true)
        .timeout(std::time::Duration::from_secs(120))
        .build()
        .map_err(|e| e.to_string())?;
    let mut seen = HashSet::new();
    let mut total = 0;
    for archive in &platform.archives {
        if reuse && archive.skills.is_none() {
            continue;
        }
        let mut response = client
            .get(&archive.url)
            .send()
            .await
            .and_then(|r| r.error_for_status())
            .map_err(|e| format!("下载 CLI 或 Skills 失败：{}", e.without_url()))?;
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
            if bytes.len().saturating_add(chunk.len()) > MAX_BYTES {
                return Err("安装包过大".into());
            }
            bytes.extend_from_slice(&chunk);
        }
        unpack(archive, (!reuse).then_some(name), &bytes, stage.path(), &mut seen, &mut total)?;
    }
    if !reuse {
        let binary = stage.path().join("bin").join(name);
        verify_host_binary(&binary, recipe)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(binary, fs::Permissions::from_mode(0o700))
                .map_err(|e| e.to_string())?;
        }
    }
    if !seen.iter().any(|s| s.starts_with("skills/") && s.ends_with("/skill.md")) {
        return Err("压缩包缺少已审核的 CLI 或 Skill".into());
    }
    fs::write(
        stage.path().join("version.json"),
        serde_json::to_vec(&(&recipe.executable, &recipe.version)).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    let program = external.map(Path::to_owned).unwrap_or_else(|| target.join("bin").join(name));
    fs::write(
        stage.path().join("runtime.json"),
        serde_json::to_vec(&(program, &platform.binary_sha256)).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    fs::rename(stage.path(), &target).map_err(|e| format!("保存 CLI 安装失败：{e}"))?;
    Ok(target)
}

#[cfg(test)]
#[path = "install_tests.rs"]
mod tests;
