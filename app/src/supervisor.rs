use crate::connection::{BridgeConnection, ConnectionError};
use crate::protocol::*;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::process::{Child, Command};
use tokio::sync::{Mutex, RwLock};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SupervisorState {
    Uninitialized,
    Starting,
    Ready,
    Stopping,
    Stopped,
    Failed,
}

impl fmt::Display for SupervisorState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Uninitialized => write!(f, "Uninitialized"),
            Self::Starting => write!(f, "Starting"),
            Self::Ready => write!(f, "Ready"),
            Self::Stopping => write!(f, "Stopping"),
            Self::Stopped => write!(f, "Stopped"),
            Self::Failed => write!(f, "Failed"),
        }
    }
}

#[derive(Debug)]
pub enum SupervisorError {
    IllegalStateTransition {
        from: SupervisorState,
        to: SupervisorState,
    },
    AlreadyRunning,
    ProcessSpawnFailed(String),
    RuntimeVersion(String),
    ConnectionFailed(ConnectionError),
    HandshakeFailed(String),
    ProtocolMismatch {
        expected: u32,
        actual: u32,
    },
    Io(std::io::Error),
    Timeout,
    LockFailed(String),
}

impl fmt::Display for SupervisorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::IllegalStateTransition { from, to } => {
                write!(f, "Illegal state transition from {} to {}", from, to)
            }
            Self::AlreadyRunning => write!(f, "Another dsh instance is already running"),
            Self::ProcessSpawnFailed(s) => write!(f, "Failed to spawn process: {}", s),
            Self::RuntimeVersion(message) => f.write_str(message),
            Self::ConnectionFailed(e) => write!(f, "Connection failed: {}", e),
            Self::HandshakeFailed(s) => write!(f, "Handshake failed: {}", s),
            Self::ProtocolMismatch { expected, actual } => {
                write!(f, "Protocol version mismatch: expected {}, got {}", expected, actual)
            }
            Self::Io(e) => write!(f, "I/O error: {}", e),
            Self::Timeout => write!(f, "Operation timed out"),
            Self::LockFailed(s) => write!(f, "Failed to acquire instance lock: {}", s),
        }
    }
}

impl std::error::Error for SupervisorError {}

impl From<std::io::Error> for SupervisorError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<ConnectionError> for SupervisorError {
    fn from(e: ConnectionError) -> Self {
        Self::ConnectionFailed(e)
    }
}

#[derive(Debug, Clone)]
pub struct SupervisorStateMachine {
    current: SupervisorState,
}

impl Default for SupervisorStateMachine {
    fn default() -> Self {
        Self::new()
    }
}

impl SupervisorStateMachine {
    pub fn new() -> Self {
        Self {
            current: SupervisorState::Uninitialized,
        }
    }

    pub fn state(&self) -> SupervisorState {
        self.current
    }

    pub fn transition(&mut self, target: SupervisorState) -> Result<(), SupervisorError> {
        let valid = match (self.current, target) {
            (SupervisorState::Uninitialized, SupervisorState::Starting) => true,
            (SupervisorState::Starting, SupervisorState::Ready) => true,
            (SupervisorState::Starting, SupervisorState::Failed) => true,
            (SupervisorState::Ready, SupervisorState::Stopping) => true,
            (SupervisorState::Ready, SupervisorState::Failed) => true,
            (SupervisorState::Stopping, SupervisorState::Stopped) => true,
            (SupervisorState::Stopping, SupervisorState::Failed) => true,
            (SupervisorState::Stopped, SupervisorState::Starting) => true,
            (SupervisorState::Failed, SupervisorState::Starting) => true,
            _ => false,
        };

        if valid {
            self.current = target;
            Ok(())
        } else {
            Err(SupervisorError::IllegalStateTransition {
                from: self.current,
                to: target,
            })
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct GenerationTracker {
    current: Option<String>,
}

impl GenerationTracker {
    pub fn new() -> Self {
        Self { current: None }
    }

    pub fn current_generation(&self) -> Option<&str> {
        self.current.as_deref()
    }

    pub fn record_generation(&mut self, generation: String) -> bool {
        let changed = match &self.current {
            Some(existing) => existing != &generation,
            None => true,
        };
        self.current = Some(generation);
        changed
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileTemplateConfig {
    pub profile_name: String,
    pub bridge_bundle_path_or_url: String,
    pub disabled_rows: Vec<String>,
    pub llm_base_url: Option<String>,
    pub schema_version: u32,
}

impl Default for ProfileTemplateConfig {
    fn default() -> Self {
        Self {
            profile_name: "libadwaita".to_string(),
            bridge_bundle_path_or_url: "file:///usr/lib/dsh-libadwaita/bridge".to_string(),
            disabled_rows: vec!["hmr".to_string(), "credentials".to_string()],
            llm_base_url: None,
            schema_version: 2,
        }
    }
}

pub fn resolve_bridge_bundle_path() -> String {
    if let Ok(value) = std::env::var("DSH_BRIDGE_BUNDLE") {
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }

    let system_path = Path::new("/usr/lib/dsh-libadwaita/bridge");
    if system_path.exists() {
        return system_path.display().to_string();
    }

    let dev_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../bridge/dist/profile");
    dev_path
        .canonicalize()
        .unwrap_or(dev_path)
        .display()
        .to_string()
}

pub fn generate_profile_package_json(config: &ProfileTemplateConfig) -> String {
    let bridge_dep = if config.bridge_bundle_path_or_url.starts_with("file:") {
        config.bridge_bundle_path_or_url.clone()
    } else {
        format!("file:{}", config.bridge_bundle_path_or_url)
    };

    let root = serde_json::json!({
        "name": format!("{}-profile", config.profile_name),
        "version": "0.1.0",
        "private": true,
        "dsh": {
            "profile": {
                "bundles": [
                    "@deepseek-ai/dsh-base",
                    "@dsh-libadwaita/bridge"
                ]
            }
        },
        "dependencies": {
            "@dsh-libadwaita/bridge": bridge_dep
        },
        "managedProfile": {
            "schemaVersion": config.schema_version
        }
    });

    serde_json::to_string_pretty(&root).unwrap_or_else(|_| "{}".to_string())
}

pub fn generate_cordis_patch_yml(config: &ProfileTemplateConfig) -> String {
    let mut out = String::new();
    for row in &config.disabled_rows {
        if row == "hmr" {
            out.push_str("- id: hmr\n  name: '@deepseek-ai/dsh-hmr'\n  disabled: true\n  config:\n    root: []\n");
        } else if row == "credentials" {
            out.push_str("- id: credentials\n  name: '@deepseek-ai/dsh-credentials-local'\n  disabled: true\n");
        } else {
            out.push_str(&format!("- id: {}\n  disabled: true\n", row));
        }
    }
    if let Some(base_url) = &config.llm_base_url {
        out.push_str(&format!(
            "- id: llm-deepseek\n  name: '@deepseek-ai/dsh-llm-deepseek-api-key'\n  config:\n    baseURL: {}\n",
            base_url
        ));
    }
    out
}

pub fn ensure_managed_profile(
    dsh_home: &Path,
    config: &ProfileTemplateConfig,
) -> Result<bool, SupervisorError> {
    let profile_dir = dsh_home.join("profiles").join(&config.profile_name);
    let nm_scope_dir = profile_dir.join("node_modules/@dsh-libadwaita");
    fs::create_dir_all(&nm_scope_dir)?;
    let link_path = nm_scope_dir.join("bridge");
    let target_dir = bridge_bundle_dir(config);
    link_bridge_bundle(&profile_dir, &link_path, target_dir)?;

    let pkg_path = profile_dir.join("package.json");
    let expected: serde_json::Value = serde_json::from_str(&generate_profile_package_json(config))
        .map_err(std::io::Error::other)?;
    let existing = read_optional(&pkg_path)?;
    let mut manifest = match &existing {
        Some(content) => serde_json::from_str(content).map_err(std::io::Error::other)?,
        None => expected.clone(),
    };
    let original = manifest.clone();
    manifest["managedProfile"]["schemaVersion"] = expected["managedProfile"]["schemaVersion"].clone();
    manifest["dependencies"]["@dsh-libadwaita/bridge"] = expected["dependencies"]["@dsh-libadwaita/bridge"].clone();
    if let Some(dependencies) = manifest["dependencies"].as_object_mut() {
        dependencies.remove("@deepseek-ai/dsh-base");
    }
    let bundles = &mut manifest["dsh"]["profile"]["bundles"];
    if bundles.is_null() {
        *bundles = expected["dsh"]["profile"]["bundles"].clone();
    }
    let changed = existing.is_none() || original != manifest;
    if changed {
        let content = serde_json::to_string_pretty(&manifest).map_err(std::io::Error::other)?;
        fs::write(pkg_path, content)?;
    }

    let patch_path = profile_dir.join("cordis.patch.yml");
    let workspace_path = profile_dir.join("pnpm-workspace.yaml");
    let patch_created = write_if_missing(&patch_path, &generate_cordis_patch_yml(config))?;
    let workspace_created = write_if_missing(
        &workspace_path,
        "packages:\n  - .\n\nnodeLinker: hoisted\nautoInstallPeers: false\n",
    )?;
    Ok(changed || patch_created || workspace_created)
}

fn link_bridge_bundle(profile_dir: &Path, link_path: &Path, target_dir: &Path) -> std::io::Result<()> {
    let target_dir = std::path::absolute(target_dir)?;
    if fs::read_link(link_path).ok().as_deref() == Some(target_dir.as_path()) {
        return Ok(());
    }
    if link_path.is_symlink() {
        fs::remove_file(link_path)?;
    } else if link_path.exists() {
        let package: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(link_path.join("package.json"))?)
                .map_err(std::io::Error::other)?;
        if package["name"].as_str() != Some("@dsh-libadwaita/bridge") {
            return Err(std::io::Error::other(format!("Unexpected package at {}", link_path.display())));
        }
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let backup = profile_dir.join(format!(".previous-bridge-{stamp}"));
        fs::rename(link_path, &backup)?;
        if let Err(error) = std::os::unix::fs::symlink(&target_dir, link_path) {
            fs::rename(backup, link_path)?;
            return Err(error);
        }
        return Ok(());
    }
    std::os::unix::fs::symlink(target_dir, link_path)
}

fn bridge_bundle_dir(config: &ProfileTemplateConfig) -> &Path {
    let path = &config.bridge_bundle_path_or_url;
    Path::new(path.strip_prefix("file:").unwrap_or(path))
}

fn read_optional(path: &Path) -> std::io::Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(content) => Ok(Some(content)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn write_if_missing(path: &Path, content: &str) -> std::io::Result<bool> {
    use std::io::Write;
    match OpenOptions::new().write(true).create_new(true).open(path) {
        Ok(mut file) => {
            file.write_all(content.as_bytes())?;
            Ok(true)
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(error),
    }
}

pub fn set_socket_permissions_0600(path: &Path) -> Result<(), SupervisorError> {
    let permissions = fs::Permissions::from_mode(0o600);
    fs::set_permissions(path, permissions)?;
    Ok(())
}

pub fn resolve_dsh_bin(env_value: Option<String>) -> String {
    env_value.unwrap_or_else(|| "dsh".to_string())
}

#[derive(Debug, Clone)]
pub struct SupervisorConfig {
    pub dsh_home: PathBuf,
    pub runtime_dir: PathBuf,
    pub dsh_bin: String,
    pub client_version: String,
    pub profile_config: ProfileTemplateConfig,
    pub handshake_timeout: Duration,
    pub shutdown_timeout: Duration,
}

impl Default for SupervisorConfig {
    fn default() -> Self {
        let dsh_home = match std::env::var("XDG_DATA_HOME") {
            Ok(val) if !val.is_empty() => PathBuf::from(val).join("dsh-libadwaita"),
            _ => {
                let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
                PathBuf::from(home).join(".local/share/dsh-libadwaita")
            }
        };

        let runtime_dir = match std::env::var("XDG_RUNTIME_DIR") {
            Ok(val) if !val.is_empty() => PathBuf::from(val).join("dsh-libadwaita"),
            _ => {
                let uid = unsafe { libc::getuid() };
                PathBuf::from(format!("/tmp/dsh-libadwaita-{}", uid))
            }
        };

        let dsh_bin = resolve_dsh_bin(std::env::var("DSH_BIN").ok());

        Self {
            dsh_home,
            runtime_dir,
            dsh_bin,
            client_version: "0.1.0".to_string(),
            profile_config: ProfileTemplateConfig::default(),
            handshake_timeout: Duration::from_secs(20),
            shutdown_timeout: Duration::from_secs(5),
        }
    }
}

pub struct HarnessSupervisor {
    config: SupervisorConfig,
    state_machine: Mutex<SupervisorStateMachine>,
    generation_tracker: Mutex<GenerationTracker>,
    connection: RwLock<Option<BridgeConnection>>,
    child: Mutex<Option<Child>>,
    lock_file: Mutex<Option<File>>,
    socket_path: RwLock<Option<PathBuf>>,
    stdout_purity_violations: Arc<AtomicUsize>,
}

impl HarnessSupervisor {
    pub fn new(config: SupervisorConfig) -> Self {
        Self {
            config,
            state_machine: Mutex::new(SupervisorStateMachine::new()),
            generation_tracker: Mutex::new(GenerationTracker::new()),
            connection: RwLock::new(None),
            child: Mutex::new(None),
            lock_file: Mutex::new(None),
            socket_path: RwLock::new(None),
            stdout_purity_violations: Arc::new(AtomicUsize::new(0)),
        }
    }

    pub async fn state(&self) -> SupervisorState {
        self.state_machine.lock().await.state()
    }

    pub async fn generation_id(&self) -> Option<String> {
        self.generation_tracker.lock().await.current_generation().map(str::to_string)
    }

    pub async fn connection(&self) -> Option<BridgeConnection> {
        self.connection.read().await.clone()
    }

    pub fn stdout_purity_violations(&self) -> usize {
        self.stdout_purity_violations.load(Ordering::Acquire)
    }

    pub async fn socket_path(&self) -> Option<PathBuf> {
        self.socket_path.read().await.clone()
    }

    pub async fn start(&self) -> Result<InitializeResult, SupervisorError> {
        {
            let mut sm = self.state_machine.lock().await;
            sm.transition(SupervisorState::Starting)?;
        }

        let result = self.start_inner().await;
        if result.is_err() {
            if let Some(mut child) = self.child.lock().await.take() {
                let _ = child.kill().await;
            }
            if let Some(path) = self.socket_path.write().await.take() {
                let _ = fs::remove_file(path);
            }
            self.cleanup_lock();
            let _ = self.state_machine.lock().await.transition(SupervisorState::Failed);
        }
        result
    }

    fn dsh_command(&self) -> Command {
        if self.config.dsh_bin.ends_with(".js") {
            let mut cmd = Command::new("node");
            cmd.arg(&self.config.dsh_bin);
            cmd
        } else {
            Command::new(&self.config.dsh_bin)
        }
    }

    async fn check_runtime_version(&self) -> Result<String, SupervisorError> {
        let manifest_path = bridge_bundle_dir(&self.config.profile_config).join("package.json");
        let manifest = fs::read_to_string(&manifest_path).map_err(|err| {
            SupervisorError::RuntimeVersion(format!(
                "Could not read the bridge manifest at {}: {err}. Build or install the bridge bundle.",
                manifest_path.display()
            ))
        })?;
        let manifest: serde_json::Value = serde_json::from_str(&manifest).map_err(std::io::Error::other)?;
        let required = manifest["engines"]["dsh"].as_str().ok_or_else(|| {
            SupervisorError::RuntimeVersion("The bridge manifest does not declare a compatible dsh version.".into())
        })?;
        let mut cmd = self.dsh_command();
        cmd.arg("--version")
            .env("DSH_HOME", &self.config.dsh_home)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let bin = &self.config.dsh_bin;
        let output = tokio::time::timeout(Duration::from_secs(5), cmd.output())
            .await
            .map_err(|_| SupervisorError::RuntimeVersion(format!("Timed out checking {bin} --version.")))?
            .map_err(|err| SupervisorError::RuntimeVersion(format!(
                "Could not run {bin} --version: {err}. Install dsh or set DSH_BIN."
            )))?;
        let actual = String::from_utf8_lossy(&output.stdout);
        let actual = actual.trim();
        if !output.status.success() || actual.is_empty() {
            return Err(SupervisorError::RuntimeVersion(format!("Could not determine the version of {bin} ({}).", output.status)));
        }
        if actual != required {
            return Err(SupervisorError::RuntimeVersion(format!(
                "Incompatible dsh at {bin}: found {actual}, but this bridge supports {required}. Select a compatible installation with DSH_BIN."
            )));
        }
        Ok(actual.to_owned())
    }

    async fn start_inner(&self) -> Result<InitializeResult, SupervisorError> {
        let dsh_version = self.check_runtime_version().await?;
        fs::create_dir_all(&self.config.dsh_home)?;

        let lock_path = self.config.dsh_home.join(".instance.lock");
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(&lock_path)
            .map_err(|e| SupervisorError::LockFailed(e.to_string()))?;

        unsafe {
            if libc::flock(std::os::unix::io::AsRawFd::as_raw_fd(&lock), libc::LOCK_EX | libc::LOCK_NB) != 0 {
                return Err(SupervisorError::AlreadyRunning);
            }
        }
        *self.lock_file.lock().await = Some(lock);
        ensure_managed_profile(&self.config.dsh_home, &self.config.profile_config)?;

        fs::create_dir_all(&self.config.runtime_dir)?;
        let _ = fs::set_permissions(&self.config.runtime_dir, fs::Permissions::from_mode(0o700));

        let sock_name = format!(
            "dsh-{}-{}.sock",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        );
        let socket_path = self.config.runtime_dir.join(sock_name);
        *self.socket_path.write().await = Some(socket_path.clone());

        let mut cmd = self.dsh_command();
        cmd.arg("--profile")
            .arg(&self.config.profile_config.profile_name)
            .env("DSH_HOME", &self.config.dsh_home)
            .env("XDG_RUNTIME_DIR", &self.config.runtime_dir)
            .env("DSH_LIBADWAITA_SOCKET", &socket_path)
            .kill_on_drop(true)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());

        unsafe {
            cmd.pre_exec(|| {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }

        let mut child = cmd.spawn().map_err(|err| SupervisorError::ProcessSpawnFailed(err.to_string()))?;

        if let Some(mut stdout) = child.stdout.take() {
            let violations = self.stdout_purity_violations.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 1024];
                use tokio::io::AsyncReadExt;
                while let Ok(n) = stdout.read(&mut buf).await {
                    if n == 0 {
                        break;
                    }
                    violations.fetch_add(n, Ordering::Release);
                }
            });
        }

        *self.child.lock().await = Some(child);

        let connect_deadline = tokio::time::Instant::now() + self.config.handshake_timeout;
        let mut connection = None;

        while tokio::time::Instant::now() < connect_deadline {
            {
                let mut guard = self.child.lock().await;
                if let Some(c) = guard.as_mut() {
                    if let Ok(Some(status)) = c.try_wait() {
                        return Err(SupervisorError::ProcessSpawnFailed(format!(
                            "child process exited prematurely with status: {}",
                            status
                        )));
                    }
                }
            }
            if socket_path.exists() {
                let _ = set_socket_permissions_0600(&socket_path);
                if let Ok(conn) = BridgeConnection::connect_unix(&socket_path).await {
                    connection = Some(conn);
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }

        let conn = match connection {
            Some(c) => c,
            None => {
                return Err(SupervisorError::Timeout);
            }
        };

        let init_params = InitializeParams {
            client_version: self.config.client_version.clone(),
            protocol_version: PROTOCOL_VERSION,
            capabilities: Some(ClientCapabilities::default()),
        };

        let init_result: InitializeResult = match conn
            .call(METHOD_INITIALIZE, init_params, self.config.handshake_timeout)
            .await
        {
            Ok(res) => res,
            Err(e) => {
                return Err(SupervisorError::HandshakeFailed(e.to_string()));
            }
        };

        if init_result.protocol_version != PROTOCOL_VERSION {
            return Err(SupervisorError::ProtocolMismatch {
                expected: PROTOCOL_VERSION,
                actual: init_result.protocol_version,
            });
        }

        if init_result.dsh_version != dsh_version {
            return Err(SupervisorError::HandshakeFailed(format!(
                "dsh reported version {} after the version check found {dsh_version}",
                init_result.dsh_version
            )));
        }

        self.generation_tracker
            .lock()
            .await
            .record_generation(init_result.generation_id.clone());

        *self.connection.write().await = Some(conn);

        {
            let mut sm = self.state_machine.lock().await;
            sm.transition(SupervisorState::Ready)?;
        }

        Ok(init_result)
    }

    pub async fn stop(&self) -> Result<(), SupervisorError> {
        {
            let mut sm = self.state_machine.lock().await;
            let _ = sm.transition(SupervisorState::Stopping);
        }

        if let Some(conn) = self.connection.write().await.take() {
            let _ = conn
                .call::<serde_json::Value, ShutdownResult>(
                    METHOD_SHUTDOWN,
                    serde_json::json!({}),
                    self.config.shutdown_timeout,
                )
                .await;
            let _ = conn.close().await;
        }

        let mut child_guard = self.child.lock().await;
        if let Some(mut child) = child_guard.take() {
            let wait_fut = child.wait();
            match tokio::time::timeout(self.config.shutdown_timeout, wait_fut).await {
                Ok(_) => {}
                Err(_) => {
                    let _ = child.kill().await;
                }
            }
        }

        if let Some(path) = self.socket_path.write().await.take() {
            let _ = fs::remove_file(path);
        }

        self.cleanup_lock();

        {
            let mut sm = self.state_machine.lock().await;
            let _ = sm.transition(SupervisorState::Stopped);
        }

        Ok(())
    }

    fn cleanup_lock(&self) {
        if let Ok(mut guard) = self.lock_file.try_lock() {
            if let Some(file) = guard.take() {
                let lock_path = self.config.dsh_home.join(".instance.lock");
                let _ = fs::remove_file(lock_path);
                drop(file);
            }
        }
    }
}
