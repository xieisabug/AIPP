use super::shared_components::{kill_process_group_by_pid, SharedPreviewUtils};
use crate::utils::background_process::{background_command, background_group_command};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::Path;
use std::process::{Child, Stdio};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;
use tokio::time::{sleep, Instant};

#[cfg(test)]
#[path = "preview_runtime_tests.rs"]
mod preview_runtime_tests;

pub(super) trait PreviewProcess {
    fn running(&mut self) -> Result<bool, String>;
    fn stop(&mut self) -> Result<(), String>;
}

impl PreviewProcess for Child {
    fn running(&mut self) -> Result<bool, String> {
        self.try_wait().map(|exit| exit.is_none()).map_err(|e| e.to_string())
    }

    fn stop(&mut self) -> Result<(), String> {
        // The child handle is retained until reaped. Never infer ownership from a port.
        if !self.running()? {
            return Ok(());
        }
        if let Err(error) = kill_process_group_by_pid(self.id()) {
            tracing::warn!(%error, "preview process group shutdown failed");
        }
        if self.running()? {
            self.kill().map_err(|e| e.to_string())?;
        }
        self.wait().map_err(|e| e.to_string())?;
        Ok(())
    }
}

#[derive(Clone)]
pub(super) struct Request {
    key: String,
    generation: Arc<()>,
}

struct Slot<P> {
    generation: Arc<()>,
    process: Option<P>,
}

pub(super) struct Servers<P = Child>(Mutex<HashMap<String, Slot<P>>>);

impl<P> Default for Servers<P> {
    fn default() -> Self {
        Self(Mutex::new(HashMap::new()))
    }
}

impl<P: PreviewProcess> Servers<P> {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Slot<P>>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn begin(&self, key: &str) -> Result<Request, String> {
        let request = Request { key: key.to_owned(), generation: Arc::new(()) };
        let previous = self.lock().insert(key.to_owned(), Slot {
            generation: request.generation.clone(),
            process: None,
        });
        if let Some(mut process) = previous.and_then(|slot| slot.process) {
            if let Err(error) = process.stop() {
                self.close_if_current(&request)?;
                return Err(error);
            }
        }
        Ok(request)
    }

    fn attach(&self, request: &Request, mut process: P) -> Result<(), String> {
        {
            let mut slots = self.lock();
            if let Some(slot) = slots.get_mut(&request.key) {
                if Arc::ptr_eq(&slot.generation, &request.generation) && slot.process.is_none() {
                    slot.process = Some(process);
                    return Ok(());
                }
            }
        }
        process.stop()?;
        Err("预览已关闭或被替换".into())
    }

    fn running(&self, request: &Request) -> Result<bool, String> {
        let mut slots = self.lock();
        let process = slots.get_mut(&request.key)
            .filter(|slot| Arc::ptr_eq(&slot.generation, &request.generation))
            .and_then(|slot| slot.process.as_mut());
        match process {
            Some(child) => child.running(),
            None => Ok(false),
        }
    }

    pub(super) fn close(&self, key: &str) -> Result<(), String> {
        self.remove(key, None)
    }

    pub(super) fn close_if_current(&self, request: &Request) -> Result<(), String> {
        self.remove(&request.key, Some(&request.generation))
    }

    fn remove(&self, key: &str, generation: Option<&Arc<()>>) -> Result<(), String> {
        if let Some(mut child) = self.take_process(key, generation) {
            child.stop()?;
        }
        Ok(())
    }

    fn take_process(&self, key: &str, generation: Option<&Arc<()>>) -> Option<P> {
        let mut slots = self.lock();
        if let Some(expected) = generation {
            if !Arc::ptr_eq(&slots.get(key)?.generation, expected) {
                return None;
            }
        }
        slots.remove(key)?.process
    }

    async fn wait_ready<F: std::future::Future<Output = bool> + Send>(
        &self, request: &Request, timeout: Duration, mut probe: impl FnMut() -> F + Send,
    ) -> Result<(), String>
    where
        P: Send + 'static,
    {
        let deadline = Instant::now() + timeout;
        let error = loop {
            match self.running(request) {
                Ok(false) => break "预览进程已退出或请求已被替换".to_owned(),
                Err(error) => break error,
                Ok(true) => {}
            }
            if probe().await {
                match self.running(request) {
                    Ok(true) => return Ok(()),
                    Ok(false) => break "预览进程已退出或请求已被替换".to_owned(),
                    Err(error) => break error,
                }
            }
            if Instant::now() >= deadline {
                break "服务器启动超时".to_owned();
            }
            sleep(Duration::from_millis(250)).await;
        };
        if let Some(mut process) = self.take_process(&request.key, Some(&request.generation)) {
            tokio::task::spawn_blocking(move || process.stop()).await.map_err(|e| e.to_string())??;
        }
        Err(error)
    }
}

// 依赖安装期间 Vite 还未监听，其他窗口和截图任务不能重复选中相同端口。
static STARTING_PORTS: LazyLock<Mutex<HashSet<u16>>> = LazyLock::new(Default::default);

struct PortReservation(u16);

impl PortReservation {
    fn reserve(ports: Range<u16>, available: impl Fn(u16) -> bool) -> Result<Self, String> {
        let mut starting = STARTING_PORTS.lock().unwrap_or_else(|e| e.into_inner());
        for port in ports {
            if !starting.contains(&port) && available(port) {
                starting.insert(port);
                return Ok(Self(port));
            }
        }
        Err("No available port found".into())
    }
}

impl Drop for PortReservation {
    fn drop(&mut self) {
        STARTING_PORTS.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.0);
    }
}

pub(super) struct Session {
    servers: &'static Servers,
    request: Request,
    pub port: u16,
    _reservation: PortReservation,
}

impl Session {
    pub async fn wait(&self, timeout: Duration) -> Result<(), String> {
        let address = (std::net::Ipv4Addr::LOCALHOST, self.port);
        self.servers.wait_ready(&self.request, timeout, move || async move {
            matches!(tokio::time::timeout(Duration::from_millis(200),
                tokio::net::TcpStream::connect(address)).await, Ok(Ok(_)))
        }).await
    }

    pub fn close(&self) -> Result<(), String> {
        self.servers.close_if_current(&self.request)
    }
}

impl Servers {
    pub(super) fn launch(
        &'static self, key: &str, ports: Range<u16>,
        build: impl FnOnce(u16) -> Result<Child, Box<dyn std::error::Error>>,
    ) -> Result<Session, String> {
        let reservation = PortReservation::reserve(ports, |port| {
            use std::net::TcpListener;
            let local_available = TcpListener::bind(("127.0.0.1", port)).is_ok();
            local_available && TcpListener::bind(("0.0.0.0", port)).is_ok()
        })?;
        let port = reservation.0;
        let request = self.begin(key)?;
        let child = match build(port) {
            Ok(child) => child,
            Err(error) => {
                self.close_if_current(&request)?;
                return Err(error.to_string());
            }
        };
        self.attach(&request, child)?;
        Ok(Session { servers: self, request, port, _reservation: reservation })
    }
}

#[derive(Clone, Copy)]
pub(super) enum Framework {
    React,
    Vue,
}

/// Called only on a blocking worker, including template and dependency setup.
pub(super) fn start_server(
    utils: &SharedPreviewUtils, framework: Framework, project: &Path, port: u16, install: bool,
) -> Result<Child, Box<dyn std::error::Error>> {
    let bun = utils.get_bun_executable()?;
    let manifest = project.join("package.json");
    if !manifest.exists() {
        return Err(format!("package.json 不存在: {manifest:?}").into());
    }
    if matches!(framework, Framework::React) {
        utils.setup_bunfig_cache(project)?;
    }
    if install || !project.join("node_modules").exists() {
        let output = background_command(&bun).args(["install", "--force"]).current_dir(project)
            .output().map_err(|e| format!("无法执行 bun install: {e}"))?;
        if !output.status.success() {
            return Err(format!("Bun install 失败:\nStderr: {}\nStdout: {}",
                String::from_utf8_lossy(&output.stderr), String::from_utf8_lossy(&output.stdout)).into());
        }
    }
    let mut command = background_group_command(bun);
    match framework {
        Framework::React => command.args(["x", "vite"]),
        Framework::Vue => command.args(["run", "dev", "--"]),
    };
    command.args(["--port", &port.to_string(), "--strictPort", "--host", "127.0.0.1"])
        .current_dir(project).stdout(Stdio::null()).stderr(Stdio::null())
        .spawn().map_err(|e| format!("无法启动 Vite 服务器: {e}").into())
}
