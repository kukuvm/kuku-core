use std::fmt;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::{KukuError, Result};
use crate::integration::VmRuntime;
use crate::playback::AutomationScript;
use crate::vm::{DEFAULT_RESOLUTION, VmConfig, VmId};

/// Current schema version for `data_dir/settings.json` (`docs/17` §6.2).
pub const SETTINGS_SCHEMA_VERSION: u32 = 2;

fn default_schema_version() -> u32 {
    SETTINGS_SCHEMA_VERSION
}

fn default_display_backend() -> String {
    "embedded".to_owned()
}

fn default_cores() -> u8 {
    4
}

fn default_memory_mb() -> u32 {
    4096
}

fn default_resolution() -> (u32, u32) {
    DEFAULT_RESOLUTION
}

fn default_refresh_rate() -> u32 {
    144
}

fn default_active_keymap_package() -> String {
    "com.kukuvm.default".to_owned()
}

fn default_true() -> bool {
    true
}

fn default_bg_fps() -> u32 {
    15
}

fn default_close_action() -> String {
    "ask".to_owned()
}

fn default_viewport_cursor() -> String {
    "default".to_owned()
}

fn default_mcp_port() -> u16 {
    17580
}

fn default_remote_port() -> u16 {
    17582
}

/// Default port offset added to a running VM's loopback ADB port (`5555 -> 15555`, `5557 -> 15557`)
/// when opt-in LAN/remote ADB forwarding (`lan_adb_enabled = true`) is turned on.
pub const DEFAULT_LAN_ADB_PORT_OFFSET: u16 = 10_000;

fn default_lan_adb_port_offset() -> u16 {
    DEFAULT_LAN_ADB_PORT_OFFSET
}

/// Upstream proxy protocol forwarded for guest Android network traffic.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProxyProtocol {
    #[default]
    Socks5,
    Http,
}

impl ProxyProtocol {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Socks5 => "socks5",
            Self::Http => "http",
        }
    }
}

/// Global upstream SOCKS5 / HTTP proxy configuration for guest VM traffic.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxyConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub protocol: ProxyProtocol,
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub port: u16,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
}

impl ProxyConfig {
    /// Returns `true` when proxy forwarding is enabled and has a non-empty host + port.
    pub fn is_active(&self) -> bool {
        self.enabled && !self.host.trim().is_empty() && self.port > 0
    }

    /// Validates proxy fields against malformed hosts, zero ports, and control characters.
    pub fn validate(&self) -> Result<()> {
        if !self.enabled {
            return Ok(());
        }
        let host = self.host.trim();
        if host.is_empty() || host.len() > 255 {
            return Err(KukuError::InvalidConfig(
                "Proxy host must be 1..=255 characters when proxy is enabled".to_owned(),
            ));
        }
        if host
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '/' | '\\' | '@'))
        {
            return Err(KukuError::InvalidConfig(format!(
                "Proxy host contains invalid characters: {host:?}"
            )));
        }
        if self.port == 0 {
            return Err(KukuError::InvalidConfig(
                "Proxy port must be between 1 and 65535 when proxy is enabled".to_owned(),
            ));
        }
        if let Some(ref user) = self.username
            && (user.len() > 255 || user.bytes().any(|b| b < 0x20 || b == 0x7f))
        {
            return Err(KukuError::InvalidConfig(
                "Proxy username must not exceed 255 bytes or contain control characters"
                    .to_owned(),
            ));
        }
        if let Some(ref pass) = self.password
            && (pass.len() > 255 || pass.bytes().any(|b| b < 0x20 || b == 0x7f))
        {
            return Err(KukuError::InvalidConfig(
                "Proxy password must not exceed 255 bytes or contain control characters"
                    .to_owned(),
            ));
        }
        Ok(())
    }
}

/// Detects the host OS preferred language tag (`AppleLanguages` / `AppleLocale` on macOS,
/// or `LC_ALL` / `LANG`), falling back cleanly to `"en"`.
pub fn detect_os_locale_tag() -> String {
    #[cfg(target_os = "macos")]
    {
        if let Ok(out) = std::process::Command::new("defaults")
            .args(["read", "-g", "AppleLanguages"])
            .output()
            && out.status.success() {
                let txt = String::from_utf8_lossy(&out.stdout);
                for line in txt.lines() {
                    let clean = line
                        .trim()
                        .trim_matches(|c| matches!(c, '(' | ')' | ',' | '"' | '\'' | ' '));
                    if !clean.is_empty() {
                        return clean.replace('_', "-");
                    }
                }
            }
        if let Ok(out) = std::process::Command::new("defaults")
            .args(["read", "-g", "AppleLocale"])
            .output()
            && out.status.success() {
                let clean = String::from_utf8_lossy(&out.stdout)
                    .trim()
                    .trim_matches('"')
                    .to_owned();
                if !clean.is_empty() {
                    let tag = clean.split('@').next().unwrap_or(&clean).replace('_', "-");
                    if !tag.is_empty() {
                        return tag;
                    }
                }
            }
    }
    for env_key in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(raw) = std::env::var(env_key) {
            let trimmed = raw.trim();
            if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("C") && !trimmed.eq_ignore_ascii_case("POSIX") {
                let bare = trimmed
                    .split('.')
                    .next()
                    .unwrap_or(trimmed)
                    .split('@')
                    .next()
                    .unwrap_or(trimmed)
                    .replace('_', "-");
                if !bare.is_empty() {
                    return bare;
                }
            }
        }
    }
    "en".to_owned()
}

/// Normalizes an arbitrary OS/user locale tag onto one of the 10 canonical KuKuVM
/// language codes (`en`, `zh-CN`, `ja`, `es`, `de`, `pt-BR`, `ru`, `ko`, `zh-TW`, `fr`),
/// falling back strictly to `"en"` for unsupported or empty inputs.
pub fn normalize_supported_language(raw: &str) -> &'static str {
    let clean = raw.trim().replace('_', "-");
    if clean.is_empty() {
        return "en";
    }
    let lower = clean.to_ascii_lowercase();
    if lower == "zh-tw"
        || lower.starts_with("zh-tw-")
        || lower == "zh-hk"
        || lower.starts_with("zh-hk-")
        || lower == "zh-mo"
        || lower.starts_with("zh-mo-")
        || lower == "zh-hant"
        || lower.starts_with("zh-hant-")
    {
        "zh-TW"
    } else if lower == "zh"
        || lower == "cn"
        || lower == "zh-cn"
        || lower.starts_with("zh-cn-")
        || lower == "zh-sg"
        || lower.starts_with("zh-sg-")
        || lower == "zh-hans"
        || lower.starts_with("zh-hans-")
        || lower.starts_with("zh-")
    {
        "zh-CN"
    } else if lower == "ja" || lower.starts_with("ja-") {
        "ja"
    } else if lower == "es" || lower.starts_with("es-") {
        "es"
    } else if lower == "de" || lower.starts_with("de-") {
        "de"
    } else if lower == "pt" || lower.starts_with("pt-") {
        "pt-BR"
    } else if lower == "ru" || lower.starts_with("ru-") {
        "ru"
    } else if lower == "ko" || lower.starts_with("ko-") {
        "ko"
    } else if lower == "fr" || lower.starts_with("fr-") {
        "fr"
    } else {
        "en"
    }
}

fn default_language() -> String {
    normalize_supported_language(&detect_os_locale_tag()).to_owned()
}

fn default_theme() -> String {
    "dark".to_owned()
}

fn default_gpu_acceleration_mode() -> String {
    "hardware".to_owned()
}

/// Persistent global emulator preferences stored at `data_dir/settings.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppSettings {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default = "default_display_backend")]
    pub display_backend: String,
    #[serde(default)]
    pub shared_dir: Option<PathBuf>,
    #[serde(default = "default_cores")]
    pub default_cores: u8,
    #[serde(default = "default_memory_mb")]
    pub default_memory_mb: u32,
    #[serde(default = "default_resolution")]
    pub default_resolution: (u32, u32),
    #[serde(default = "default_refresh_rate")]
    pub default_refresh_rate: u32,
    #[serde(default = "default_active_keymap_package")]
    pub active_keymap_package: String,
    #[serde(default)]
    pub tos_acknowledged: bool,
    /// Maps newly posted Android guest notifications to macOS Notification Center (default: false).
    #[serde(default)]
    pub mirror_guest_notifications: bool,
    /// Displays an FPS counter pill over the live guest viewport (default: false).
    #[serde(default)]
    pub show_fps_overlay: bool,
    /// Automatically adjusts guest/window orientation on rotate requests (default: true).
    #[serde(default = "default_true")]
    pub auto_rotate_window: bool,
    /// Enables G1 background frame rate throttling when unfocused (default: true).
    #[serde(default = "default_true")]
    pub background_throttle_enabled: bool,
    /// Target FPS cap for unfocused/background instances (default: 15).
    #[serde(default = "default_bg_fps")]
    pub background_frame_cap: u32,
    /// Mutes guest audio stream when KuKuVM window is blurred or minimized (default: false).
    #[serde(default)]
    pub mute_on_minimize: bool,
    /// Allocates Android Emulator ports starting at 5554/5555 when true (default: true).
    #[serde(default = "default_true")]
    pub prefer_default_adb_port: bool,
    /// Enables the `Cmd+Shift+H` Boss Key to hide/restore all KuKuVM windows (default: true).
    #[serde(default = "default_true")]
    pub boss_key_enabled: bool,
    /// Prevents macOS App Nap while instances run in the background (default: true).
    #[serde(default = "default_true")]
    pub prevent_app_nap: bool,
    /// Shows a confirmation dialog before closing while VMs are still running (default: false).
    #[serde(default)]
    pub confirm_on_exit: bool,
    /// Action on closing main window: `"ask"` | `"minimize_to_tray"` | `"exit"` (default: `"ask"`).
    #[serde(default = "default_close_action")]
    pub close_action: String,
    /// Enables HiDPI Retina WebGL contrast-adaptive sharpening for sharper guest rendering (default: true).
    #[serde(default = "default_true")]
    pub display_sharpening: bool,
    /// Guest viewport mouse cursor style: `"default"` | `"dot"` | `"ring"` | `"pointer"` | `"crosshair"`.
    #[serde(default = "default_viewport_cursor")]
    pub viewport_cursor: String,
    /// Enables the built-in loopback MCP HTTP/SSE debugging server (default: true).
    #[serde(default = "default_true")]
    pub mcp_enabled: bool,
    /// Loopback TCP port for KuKuVM's built-in MCP HTTP/SSE server (default: 17580).
    #[serde(default = "default_mcp_port")]
    pub mcp_port: u16,
    /// Whether newly created VMs enable Magisk Root by default (default: false; Root is optional).
    #[serde(default)]
    pub default_root_enabled: bool,
    /// Automatically installs bundled open-source third-party app stores (F-Droid & Aurora Store) once on first VM boot.
    #[serde(default = "default_true")]
    pub auto_install_open_stores: bool,
    /// Applies deep Android OS responsiveness & render optimizations automatically after VM boot (default: true).
    #[serde(default = "default_true")]
    pub deep_optimize_guest: bool,
    /// UI language code matching `src/i18n/locales/*.json` (e.g. `"en"`, `"zh-CN"`, `"ja"`).
    /// Also seeds the initial Android OS locale for newly initialized VMs.
    #[serde(default = "default_language")]
    pub language: String,
    /// UI appearance theme: `"dark"` | `"light"` | `"system"` (default: `"dark"`).
    /// Synchronized live with Android internal desktop (`ui_night_mode`).
    #[serde(default = "default_theme")]
    pub theme: String,
    /// GPU rendering acceleration mode: `"hardware"` (Apple GPU hardware acceleration, default)
    /// or `"compatible"` (software ANGLE OpenGL ES 3.1 compatibility fallback).
    #[serde(default = "default_gpu_acceleration_mode")]
    pub gpu_acceleration_mode: String,
    /// Enables Apple VideoToolbox hardware video decoding (`ANDROID_EMU_MEDIA_DECODER_VTB`) on host GPU (default: true).
    #[serde(default = "default_true")]
    pub hardware_video_decode: bool,
    /// Enables the built-in `kuku-remote` Host Agent (`KRP v1`) so authorized devices can control VMs (default: true).
    #[serde(default = "default_true")]
    pub remote_enabled: bool,
    /// TCP port for the built-in `kuku-remote` Host Agent (default: 17582).
    #[serde(default = "default_remote_port")]
    pub remote_port: u16,
    /// Enables 5-minute rotating dynamic security codes on the built-in `kuku-remote` Host Agent (default: true).
    #[serde(default = "default_true")]
    pub remote_dynamic_code_enabled: bool,
    /// Optional custom static remote password (empty = unset; can coexist with `remote_dynamic_code_enabled` and manual consent).
    #[serde(default)]
    pub remote_security_pin: String,
    /// Optional custom host display name advertised to `kuku-remote` peers.
    #[serde(default)]
    pub remote_device_name: String,
    /// Enables the `kukuvm-adb` / `kukuvm-mumu` external script compatibility surface (default: true; `docs/17` §6.2).
    #[serde(default = "default_true")]
    pub adb_compat_enabled: bool,
    /// Opt-in default `adb root` preference for non-PlayRoot instances (default: false; never auto-applied to `PlayRoot`).
    #[serde(default)]
    pub adb_root_default: bool,
    /// Automatically launches `KuKuVM.app` GUI when headless `--mcp` or compat CLI needs an owner (default: true; `docs/17` §ADR-1).
    #[serde(default = "default_true")]
    pub owner_autostart_gui: bool,
    /// Optional custom directory where `kukuvm-mumu` / `kukuvm-adb` PATH shims were installed.
    #[serde(default)]
    pub compat_bin_dir: Option<String>,
    /// Upstream SOCKS5 / HTTP proxy configuration bridged cleanly via a loopback HTTP/CONNECT proxy.
    #[serde(default)]
    pub proxy: ProxyConfig,
    /// Opt-in LAN/remote ADB TCP forwarder (`0.0.0.0:<adb_port + lan_adb_port_offset> -> 127.0.0.1:<adb_port>`, default: false).
    #[serde(default)]
    pub lan_adb_enabled: bool,
    /// Port offset added to each running VM's loopback ADB port for LAN listening (`default: 10000`, e.g. `5555 -> 15555`).
    #[serde(default = "default_lan_adb_port_offset")]
    pub lan_adb_port_offset: u16,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            schema_version: SETTINGS_SCHEMA_VERSION,
            display_backend: default_display_backend(),
            shared_dir: None,
            default_cores: default_cores(),
            default_memory_mb: default_memory_mb(),
            default_resolution: default_resolution(),
            default_refresh_rate: default_refresh_rate(),
            active_keymap_package: default_active_keymap_package(),
            tos_acknowledged: false,
            mirror_guest_notifications: false,
            show_fps_overlay: false,
            auto_rotate_window: true,
            background_throttle_enabled: true,
            background_frame_cap: 15,
            mute_on_minimize: false,
            prefer_default_adb_port: true,
            boss_key_enabled: true,
            prevent_app_nap: true,
            confirm_on_exit: false,
            close_action: default_close_action(),
            display_sharpening: true,
            viewport_cursor: default_viewport_cursor(),
            mcp_enabled: true,
            mcp_port: default_mcp_port(),
            default_root_enabled: false,
            auto_install_open_stores: true,
            deep_optimize_guest: true,
            language: default_language(),
            theme: default_theme(),
            gpu_acceleration_mode: default_gpu_acceleration_mode(),
            hardware_video_decode: true,
            remote_enabled: true,
            remote_port: default_remote_port(),
            remote_dynamic_code_enabled: true,
            remote_security_pin: String::new(),
            remote_device_name: String::new(),
            adb_compat_enabled: true,
            adb_root_default: false,
            owner_autostart_gui: true,
            compat_bin_dir: None,
            proxy: ProxyConfig::default(),
            lan_adb_enabled: false,
            lan_adb_port_offset: DEFAULT_LAN_ADB_PORT_OFFSET,
        }
    }
}

/// Structured error returned when loading or migrating `settings.json` (`docs/17` §6.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsLoadError {
    CorruptJson {
        message: String,
        backup_path: Option<PathBuf>,
    },
    Io(String),
}

impl fmt::Display for SettingsLoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CorruptJson {
                message,
                backup_path: Some(bak),
            } => write!(
                f,
                "corrupt settings.json (backed up to {}): {message}",
                bak.display()
            ),
            Self::CorruptJson {
                message,
                backup_path: None,
            } => write!(f, "corrupt settings.json: {message}"),
            Self::Io(msg) => write!(f, "failed to read settings.json: {msg}"),
        }
    }
}

impl std::error::Error for SettingsLoadError {}

/// Losslessly migrates raw `settings.json` text (including partial/legacy v0 or v1 payloads)
/// to `schema_version = 2` while rejecting non-object or malformed JSON (`docs/17` §6.2).
///
/// Returns `(settings, migrated)`, where `migrated` is `true` when the raw JSON object had
/// `schema_version < SETTINGS_SCHEMA_VERSION` or omitted any of the v2 keys
/// (`adb_compat_enabled`, `adb_root_default`, `owner_autostart_gui`, `compat_bin_dir`).
pub fn migrate_settings_with_status(
    raw: &str,
) -> std::result::Result<(AppSettings, bool), SettingsLoadError> {
    let value: serde_json::Value =
        serde_json::from_str(raw).map_err(|err| SettingsLoadError::CorruptJson {
            message: err.to_string(),
            backup_path: None,
        })?;
    let Some(obj) = value.as_object() else {
        return Err(SettingsLoadError::CorruptJson {
            message: "settings.json root must be a JSON object".to_owned(),
            backup_path: None,
        });
    };
    let raw_version = obj
        .get("schema_version")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    let missing_v2_keys = [
        "adb_compat_enabled",
        "adb_root_default",
        "owner_autostart_gui",
        "compat_bin_dir",
    ]
    .iter()
    .any(|k| !obj.contains_key(*k));
    let migrated = raw_version < u64::from(SETTINGS_SCHEMA_VERSION) || missing_v2_keys;

    let mut settings: AppSettings =
        serde_json::from_value(value).map_err(|err| SettingsLoadError::CorruptJson {
            message: err.to_string(),
            backup_path: None,
        })?;
    if settings.schema_version < SETTINGS_SCHEMA_VERSION {
        settings.schema_version = SETTINGS_SCHEMA_VERSION;
    }
    Ok((settings, migrated))
}

/// Losslessly migrates raw `settings.json` text (including partial/legacy v0 or v1 payloads)
/// to `schema_version = 2` while rejecting non-object or malformed JSON (`docs/17` §6.2).
pub fn migrate_settings(raw: &str) -> std::result::Result<AppSettings, SettingsLoadError> {
    migrate_settings_with_status(raw).map(|(settings, _)| settings)
}

/// Atomically writes `bytes` to `path` by writing and flushing a sibling `.{filename}.tmp.{pid}.{uuid}`
/// file and renaming it into place (`docs/17` §ADR-1 & §6.2).
pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty())
        .ok_or_else(|| {
            KukuError::InvalidConfig(format!(
                "atomic_write target has no valid file name: {}",
                path.display()
            ))
        })?;

    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }

    let tmp_name = format!(
        ".{file_name}.tmp.{}.{}",
        std::process::id(),
        Uuid::new_v4().simple()
    );
    let tmp_path = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(&tmp_name),
        _ => PathBuf::from(&tmp_name),
    };

    let write_res = (|| -> std::io::Result<()> {
        let mut file = std::fs::File::create(&tmp_path)?;
        file.write_all(bytes)?;
        file.flush()?;
        let _ = file.sync_all();
        drop(file);
        std::fs::rename(&tmp_path, path)?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(KukuError::Io(err));
    }
    Ok(())
}

/// Generates a 15-digit Luhn-valid IMEI string from an arbitrary numeric seed.
pub fn generate_luhn_imei(seed: u64) -> String {
    let mut digits = [0u8; 14];
    // Prefix with realistic TAC `867139`
    let prefix = [8u8, 6, 7, 1, 3, 9];
    digits[..6].copy_from_slice(&prefix);
    let mut v = seed ^ 0x5A5A_1234_9E37_79B9;
    for d in &mut digits[6..] {
        v = v.wrapping_mul(6364136223846793005).wrapping_add(1);
        *d = ((v >> 32) % 10) as u8;
    }
    let mut sum = 0u32;
    for (idx, &d) in digits.iter().enumerate() {
        let val = if idx % 2 == 1 {
            let doubled = d * 2;
            (doubled / 10) + (doubled % 10)
        } else {
            d
        };
        sum += u32::from(val);
    }
    let check = ((10 - (sum % 10)) % 10) as u8;
    let mut out = String::with_capacity(15);
    for d in digits {
        out.push(char::from(b'0' + d));
    }
    out.push(char::from(b'0' + check));
    out
}

/// Validates and normalizes an Android `SSAID` / `android_id` (empty = unset, or 16 hex digits).
pub fn normalize_android_id(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    if trimmed.len() != 16 || !trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(KukuError::InvalidConfig(format!(
            "Invalid `android_id` {raw:?}: expected 16 hexadecimal characters (e.g. `9774d56d682e549c`)"
        )));
    }
    Ok(trimmed.to_ascii_lowercase())
}

/// Validates and normalizes a unicast Ethernet/Wi-Fi MAC address (`XX:XX:XX:XX:XX:XX`, empty = unset).
pub fn normalize_mac_address(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    let parts: Vec<&str> = trimmed.split([':', '-']).collect();
    if parts.len() != 6 || parts.iter().any(|p| p.len() != 2 || !p.chars().all(|c| c.is_ascii_hexdigit())) {
        return Err(KukuError::InvalidConfig(format!(
            "Invalid `mac_address` {raw:?}: expected 6 hex octets `XX:XX:XX:XX:XX:XX` (e.g. `02:00:00:00:00:01`)"
        )));
    }
    let first_octet = u8::from_str_radix(parts[0], 16).unwrap_or(1);
    if first_octet & 0x01 != 0 {
        return Err(KukuError::InvalidConfig(format!(
            "Invalid `mac_address` {raw:?}: multicast MAC addresses (odd first octet) cannot be assigned to a NIC"
        )));
    }
    let normalized = parts
        .into_iter()
        .map(|p| p.to_ascii_lowercase())
        .collect::<Vec<_>>()
        .join(":");
    if normalized == "00:00:00:00:00:00" {
        return Err(KukuError::InvalidConfig(
            "Invalid `mac_address`: all-zero MAC `00:00:00:00:00:00` is reserved".to_owned(),
        ));
    }
    Ok(normalized)
}

/// Per-instance device identity, display density, and developer flags persisted under
/// `data_dir/profiles_vm/<vm-id>.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VmDeviceProfile {
    pub use_preset_model: bool,
    pub brand: String,
    pub model: String,
    pub device_code: String,
    pub imei: String,
    /// Optional spoofed 16-hex `settings get secure android_id` value (empty = guest default).
    pub android_id: String,
    /// Optional spoofed unicast Wi-Fi/NIC MAC address `XX:XX:XX:XX:XX:XX` (empty = guest default).
    pub mac_address: String,
    pub phone_number: String,
    /// `"auto" | "low" | "medium" | "high"`
    pub gpu_tier: String,
    /// `"tablet" | "phone" | "custom"`
    pub screen_preset_category: String,
    pub dpi: Option<u32>,
    /// Boots emulator with `-writable-system` when true (default: false for faster multi-instance).
    pub writable_system: bool,
    /// Display cutout simulation: `"none" | "tall" | "corner" | "double"`.
    pub notch_mode: String,
    /// Optional shortcut name suffix & corner badge label for macOS `.app` shortcuts (e.g. `"大号"`, `"2号"`).
    pub shortcut_badge_text: String,
    /// Corner badge pill background color for macOS `.app` shortcuts (`#rrggbb`, default `"#10b981"`).
    pub shortcut_badge_color: String,
    /// Optional per-VM Android guest OS locale override (e.g. `"en-US"`, `"zh-Hans-CN"`).
    /// When `None`, the guest OS keeps whatever locale it was initialized with (seeded from `AppSettings.language` on first boot).
    pub guest_locale: Option<String>,
}

impl Default for VmDeviceProfile {
    fn default() -> Self {
        Self {
            use_preset_model: true,
            brand: "Xiaomi".to_owned(),
            model: "MIX Fold 3".to_owned(),
            device_code: "2308CPXD0C".to_owned(),
            imei: generate_luhn_imei(20261123),
            android_id: String::new(),
            mac_address: String::new(),
            phone_number: String::new(),
            gpu_tier: "high".to_owned(),
            screen_preset_category: "tablet".to_owned(),
            dpi: None,
            writable_system: false,
            notch_mode: "none".to_owned(),
            shortcut_badge_text: String::new(),
            shortcut_badge_color: "#10b981".to_owned(),
            guest_locale: None,
        }
    }
}

/// UI-only instance grouping (`docs/03-DELIVERY-ROADMAP.md` G2).
///
/// Groups organise the multi-instance panel and **never** affect lifecycle, admission or runtime
/// semantics. Membership is stored here rather than on `VmConfig` so a group edit cannot invalidate
/// an instance configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VmGroup {
    /// Stable group identifier (slug, unique within the workspace).
    pub id: String,
    /// Display name.
    pub name: String,
    /// Optional UI accent colour (`#rrggbb`).
    pub color: Option<String>,
    /// Whether the group is collapsed in the panel.
    pub collapsed: bool,
    /// Instances belonging to this group, in display order.
    pub member_ids: Vec<VmId>,
}

impl VmGroup {
    /// Creates an empty, expanded group.
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            color: None,
            collapsed: false,
            member_ids: Vec::new(),
        }
    }

    /// Replaces the membership list.
    pub fn with_members(mut self, member_ids: Vec<VmId>) -> Self {
        self.member_ids = member_ids;
        self
    }

    /// Returns `true` when `id` belongs to this group.
    pub fn contains(&self, id: &VmId) -> bool {
        self.member_ids.iter().any(|member| member == id)
    }
}

/// Synchronizer group coordinating a primary instance and followers (`docs/06-MULTI-INSTANCE-MODEL.md`).
///
/// Multiple groups can be enabled simultaneously, allowing different VM groups with distinct
/// primaries to run synchronized manual inputs or automation scripts in parallel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncGroup {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub primary_id: Option<VmId>,
    pub member_ids: Vec<VmId>,
}

impl SyncGroup {
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            enabled: false,
            primary_id: None,
            member_ids: Vec::new(),
        }
    }

    pub fn contains_member(&self, id: &VmId) -> bool {
        self.primary_id.as_ref() == Some(id) || self.member_ids.iter().any(|m| m == id)
    }

    pub fn all_member_ids(&self) -> Vec<VmId> {
        let mut out = Vec::with_capacity(self.member_ids.len() + 1);
        if let Some(ref p) = self.primary_id {
            out.push(p.clone());
        }
        for id in &self.member_ids {
            if !out.contains(id) {
                out.push(id.clone());
            }
        }
        out
    }
}

/// Default trash retention period in days before deleted instances are auto-purged.
pub const TRASH_RETENTION_DAYS: u64 = 30;
pub const TRASH_RETENTION_MS: u64 = TRASH_RETENTION_DAYS * 24 * 60 * 60 * 1000;

/// Metadata record for a soft-deleted VM held in `data_dir/trash/vms/<id>.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrashedVmRecord {
    pub config: VmConfig,
    #[serde(default)]
    pub profile: VmDeviceProfile,
    pub deleted_at_ms: u64,
    pub expires_at_ms: u64,
    #[serde(default)]
    pub disk_bytes: u64,
}

/// Returns current Unix epoch milliseconds.
pub fn now_unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Pure-Rust file-backed persistence helper for VM configurations, global settings, and L4 automation scripts.
pub struct WorkspaceStore;

impl WorkspaceStore {
    pub fn settings_path(data_dir: &Path) -> PathBuf {
        data_dir.join("settings.json")
    }

    /// Loads and migrates `settings.json`, returning `(settings, migrated)`, or backing up any
    /// corrupt file to `settings.json.bak.<unix_ms>` before returning
    /// [`SettingsLoadError::CorruptJson`] (`docs/17` §6.2).
    pub fn load_settings_checked(
        data_dir: &Path,
    ) -> std::result::Result<(AppSettings, bool), SettingsLoadError> {
        let path = Self::settings_path(data_dir);
        let raw = match std::fs::read_to_string(&path) {
            Ok(content) => content,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Ok((AppSettings::default(), false));
            }
            Err(err) => return Err(SettingsLoadError::Io(err.to_string())),
        };

        match migrate_settings_with_status(&raw) {
            Ok((settings, migrated)) => Ok((settings, migrated)),
            Err(SettingsLoadError::CorruptJson { message, .. }) => {
                let ts = now_unix_ms();
                let mut bak_path = data_dir.join(format!("settings.json.bak.{ts}"));
                if bak_path.exists() {
                    bak_path = data_dir.join(format!(
                        "settings.json.bak.{ts}.{}",
                        Uuid::new_v4().simple()
                    ));
                }
                let backup_path = if std::fs::rename(&path, &bak_path).is_ok()
                    || std::fs::copy(&path, &bak_path).is_ok()
                {
                    Some(bak_path)
                } else {
                    None
                };
                tracing::warn!(
                    path = %path.display(),
                    backup = ?backup_path,
                    error = %message,
                    "Corrupt settings.json detected; backed up original file"
                );
                Err(SettingsLoadError::CorruptJson {
                    message,
                    backup_path,
                })
            }
            Err(other) => Err(other),
        }
    }

    pub fn load_settings(data_dir: &Path) -> AppSettings {
        Self::load_settings_checked(data_dir)
            .map(|(s, _)| s)
            .unwrap_or_default()
    }

    pub fn save_settings(data_dir: &Path, settings: &AppSettings) -> Result<()> {
        let json = serde_json::to_string_pretty(settings).map_err(|err| {
            KukuError::InvalidConfig(format!("Failed to serialize AppSettings: {err}"))
        })?;
        atomic_write(&Self::settings_path(data_dir), json.as_bytes())
    }

    pub fn vms_dir(data_dir: &Path) -> PathBuf {
        data_dir.join("vms")
    }

    pub fn save_vm_config(data_dir: &Path, config: &VmConfig) -> Result<()> {
        crate::vm::validate_safe_identifier(config.id.as_str(), "vm_id")?;
        let path = Self::vms_dir(data_dir).join(format!("{}.json", config.id.as_str()));
        let json = serde_json::to_string_pretty(config).map_err(|err| {
            KukuError::InvalidConfig(format!("Failed to serialize VmConfig: {err}"))
        })?;
        atomic_write(&path, json.as_bytes())
    }

    pub fn remove_vm_config(data_dir: &Path, id: &VmId) -> Result<()> {
        crate::vm::validate_safe_identifier(id.as_str(), "vm_id")?;
        let path = Self::vms_dir(data_dir).join(format!("{}.json", id.as_str()));
        if path.exists() {
            std::fs::remove_file(path)?;
        }
        let prof = Self::vm_profiles_dir(data_dir).join(format!("{}.json", id.as_str()));
        if prof.exists() {
            let _ = std::fs::remove_file(prof);
        }
        Ok(())
    }

    pub fn vm_profiles_dir(data_dir: &Path) -> PathBuf {
        data_dir.join("profiles_vm")
    }

    pub fn load_vm_profile(data_dir: &Path, id: &VmId) -> VmDeviceProfile {
        let path = Self::vm_profiles_dir(data_dir).join(format!("{}.json", id.as_str()));
        std::fs::read_to_string(path)
            .ok()
            .and_then(|raw| serde_json::from_str::<VmDeviceProfile>(&raw).ok())
            .unwrap_or_default()
    }

    pub fn save_vm_profile(
        data_dir: &Path,
        id: &VmId,
        profile: &VmDeviceProfile,
    ) -> Result<()> {
        crate::vm::validate_safe_identifier(id.as_str(), "vm_id")?;
        let dir = Self::vm_profiles_dir(data_dir);
        std::fs::create_dir_all(&dir)?;
        let path = dir.join(format!("{}.json", id.as_str()));
        let json = serde_json::to_string_pretty(profile).map_err(|err| {
            KukuError::InvalidConfig(format!("Failed to serialize VmDeviceProfile: {err}"))
        })?;
        std::fs::write(path, json)?;
        Ok(())
    }

    /// Path of the UI group definitions (`groups.json`).
    pub fn groups_path(data_dir: &Path) -> PathBuf {
        data_dir.join("groups.json")
    }

    /// Persists the UI group definitions, replacing any previous file.
    pub fn save_groups(data_dir: &Path, groups: &[VmGroup]) -> Result<()> {
        std::fs::create_dir_all(data_dir)?;
        let json = serde_json::to_string_pretty(groups).map_err(|err| {
            KukuError::InvalidConfig(format!("Failed to serialize VmGroup list: {err}"))
        })?;
        std::fs::write(Self::groups_path(data_dir), json)?;
        Ok(())
    }

    /// Path of the synchronizer group definitions (`sync-groups.json`).
    pub fn sync_groups_path(data_dir: &Path) -> PathBuf {
        data_dir.join("sync-groups.json")
    }

    pub fn save_sync_groups(data_dir: &Path, groups: &[SyncGroup]) -> Result<()> {
        std::fs::create_dir_all(data_dir)?;
        let json = serde_json::to_string_pretty(groups).map_err(|err| {
            KukuError::InvalidConfig(format!("Failed to serialize SyncGroup list: {err}"))
        })?;
        std::fs::write(Self::sync_groups_path(data_dir), json)?;
        Ok(())
    }

    pub fn load_sync_groups(data_dir: &Path) -> Vec<SyncGroup> {
        std::fs::read_to_string(Self::sync_groups_path(data_dir))
            .ok()
            .and_then(|raw| serde_json::from_str::<Vec<SyncGroup>>(&raw).ok())
            .unwrap_or_default()
    }

    pub fn trash_dir(data_dir: &Path) -> PathBuf {
        data_dir.join("trash")
    }

    pub fn trash_vms_dir(data_dir: &Path) -> PathBuf {
        Self::trash_dir(data_dir).join("vms")
    }

    pub fn save_trashed_vm(data_dir: &Path, record: &TrashedVmRecord) -> Result<()> {
        crate::vm::validate_safe_identifier(record.config.id.as_str(), "vm_id")?;
        let dir = Self::trash_vms_dir(data_dir);
        std::fs::create_dir_all(&dir)?;
        let path = dir.join(format!("{}.json", record.config.id.as_str()));
        let json = serde_json::to_string_pretty(record).map_err(|err| {
            KukuError::InvalidConfig(format!("Failed to serialize TrashedVmRecord: {err}"))
        })?;
        std::fs::write(path, json)?;
        Ok(())
    }

    pub fn load_trashed_vm(data_dir: &Path, id: &VmId) -> Option<TrashedVmRecord> {
        crate::vm::validate_safe_identifier(id.as_str(), "vm_id").ok()?;
        let path = Self::trash_vms_dir(data_dir).join(format!("{}.json", id.as_str()));
        std::fs::read_to_string(path)
            .ok()
            .and_then(|raw| serde_json::from_str::<TrashedVmRecord>(&raw).ok())
    }

    pub fn list_trashed_vms(data_dir: &Path) -> Vec<TrashedVmRecord> {
        let dir = Self::trash_vms_dir(data_dir);
        let Ok(entries) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut items = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("json")
                && let Ok(raw) = std::fs::read_to_string(&path)
                    && let Ok(rec) = serde_json::from_str::<TrashedVmRecord>(&raw) {
                        items.push(rec);
                    }
        }
        items.sort_by_key(|a| std::cmp::Reverse(a.deleted_at_ms));
        items
    }

    pub fn remove_trashed_vm_record(data_dir: &Path, id: &VmId) -> Result<()> {
        crate::vm::validate_safe_identifier(id.as_str(), "vm_id")?;
        let path = Self::trash_vms_dir(data_dir).join(format!("{}.json", id.as_str()));
        if path.exists() {
            std::fs::remove_file(path)?;
        }
        Ok(())
    }

    /// Loads the UI group definitions; a missing or corrupt file yields an empty list.
    pub fn load_groups(data_dir: &Path) -> Vec<VmGroup> {
        std::fs::read_to_string(Self::groups_path(data_dir))
            .ok()
            .and_then(|raw| serde_json::from_str::<Vec<VmGroup>>(&raw).ok())
            .unwrap_or_default()
    }

    /// Path of the persisted multi-instance display order (`instance-order.json`).
    pub fn instance_order_path(data_dir: &Path) -> PathBuf {
        data_dir.join("instance-order.json")
    }

    /// Persists the display order produced by `VmManager::reorder_instances`.
    pub fn save_instance_order(data_dir: &Path, order: &[VmId]) -> Result<()> {
        std::fs::create_dir_all(data_dir)?;
        let json = serde_json::to_string_pretty(order).map_err(|err| {
            KukuError::InvalidConfig(format!("Failed to serialize instance order: {err}"))
        })?;
        std::fs::write(Self::instance_order_path(data_dir), json)?;
        Ok(())
    }

    /// Loads the persisted display order; a missing or corrupt file yields an empty list.
    pub fn load_instance_order(data_dir: &Path) -> Vec<VmId> {
        std::fs::read_to_string(Self::instance_order_path(data_dir))
            .ok()
            .and_then(|raw| serde_json::from_str::<Vec<VmId>>(&raw).ok())
            .unwrap_or_default()
    }

    /// Path of the persisted per-instance virtual location map (`locations.json`, `docs/03` G5-1).
    pub fn locations_path(data_dir: &Path) -> PathBuf {
        data_dir.join("locations.json")
    }

    /// Persists the per-instance virtual location so it survives a restart.
    pub fn save_locations(
        data_dir: &Path,
        locations: &std::collections::HashMap<VmId, crate::location::LocationSource>,
    ) -> Result<()> {
        std::fs::create_dir_all(data_dir)?;
        let json = serde_json::to_string_pretty(locations).map_err(|err| {
            KukuError::InvalidConfig(format!("Failed to serialize virtual locations: {err}"))
        })?;
        std::fs::write(Self::locations_path(data_dir), json)?;
        Ok(())
    }

    /// Loads the persisted virtual location map; a missing or corrupt file yields an empty map.
    ///
    /// Entries whose stored point no longer validates are dropped rather than surfaced, so a hand-
    /// edited `NaN` cannot break the next launch.
    pub fn load_locations(
        data_dir: &Path,
    ) -> std::collections::HashMap<VmId, crate::location::LocationSource> {
        std::fs::read_to_string(Self::locations_path(data_dir))
            .ok()
            .and_then(|raw| {
                serde_json::from_str::<std::collections::HashMap<VmId, crate::location::LocationSource>>(
                    &raw,
                )
                .ok()
            })
            .map(|map| {
                map.into_iter()
                    .filter(|(_, source)| source.validate().is_ok())
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn load_all_vm_configs(data_dir: &Path) -> Vec<VmConfig> {
        let dir = Self::vms_dir(data_dir);
        let Ok(entries) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut configs = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("json")
                && let Ok(raw) = std::fs::read_to_string(&path)
                    && let Ok(cfg) = serde_json::from_str::<VmConfig>(&raw) {
                        configs.push(cfg);
                    }
        }
        configs.sort_by(|a, b| a.name.cmp(&b.name));
        configs
    }

    pub fn scripts_dir(data_dir: &Path) -> PathBuf {
        data_dir.join("scripts")
    }

    fn sanitize_script_filename(name: &str) -> String {
        let cleaned: String = name
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
            .collect();
        if cleaned.is_empty() {
            "unnamed_script".to_owned()
        } else {
            cleaned
        }
    }

    pub fn save_script(data_dir: &Path, script: &AutomationScript) -> Result<PathBuf> {
        let dir = Self::scripts_dir(data_dir);
        std::fs::create_dir_all(&dir)?;
        let path = dir.join(format!("{}.json", Self::sanitize_script_filename(&script.name)));
        std::fs::write(&path, script.to_json()?)?;
        Ok(path)
    }

    pub fn load_script(data_dir: &Path, name: &str) -> Result<AutomationScript> {
        let path = Self::scripts_dir(data_dir)
            .join(format!("{}.json", Self::sanitize_script_filename(name)));
        let raw = std::fs::read_to_string(&path).map_err(|err| {
            KukuError::Automation(format!("Script '{name}' not found at {}: {err}", path.display()))
        })?;
        AutomationScript::from_json(&raw)
    }

    pub fn list_scripts(data_dir: &Path) -> Vec<AutomationScript> {
        let dir = Self::scripts_dir(data_dir);
        let Ok(entries) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut scripts = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("json")
                && let Ok(raw) = std::fs::read_to_string(&path)
                    && let Ok(script) = AutomationScript::from_json(&raw) {
                        scripts.push(script);
                    }
        }
        scripts.sort_by(|a, b| a.name.cmp(&b.name));
        scripts
    }

    pub fn delete_script(data_dir: &Path, name: &str) -> Result<()> {
        let path = Self::scripts_dir(data_dir)
            .join(format!("{}.json", Self::sanitize_script_filename(name)));
        if path.exists() {
            std::fs::remove_file(path)?;
        }
        Ok(())
    }

    /// Directory holding live per-instance [`VmRuntime`] manifests (`data_dir/runtime`).
    pub fn runtime_dir(data_dir: &Path) -> PathBuf {
        data_dir.join("runtime")
    }

    /// Path to a single VM's runtime manifest (`data_dir/runtime/<vm_id>.json`).
    pub fn runtime_manifest_path(data_dir: &Path, id: &VmId) -> PathBuf {
        Self::runtime_dir(data_dir).join(format!("{}.json", id.as_str()))
    }

    /// Atomically persists a [`VmRuntime`] manifest (`docs/17` §ADR-1).
    pub fn save_vm_runtime(data_dir: &Path, rt: &VmRuntime) -> Result<()> {
        crate::vm::validate_safe_identifier(rt.vm_id.as_str(), "vm_id")?;
        let path = Self::runtime_manifest_path(data_dir, &rt.vm_id);
        let json = serde_json::to_string_pretty(rt).map_err(|err| {
            KukuError::InvalidConfig(format!("Failed to serialize VmRuntime: {err}"))
        })?;
        atomic_write(&path, json.as_bytes())
    }

    /// Loads a persisted [`VmRuntime`] manifest if present and valid.
    pub fn load_vm_runtime(data_dir: &Path, id: &VmId) -> Option<VmRuntime> {
        crate::vm::validate_safe_identifier(id.as_str(), "vm_id").ok()?;
        let path = Self::runtime_manifest_path(data_dir, id);
        std::fs::read_to_string(path)
            .ok()
            .and_then(|raw| serde_json::from_str::<VmRuntime>(&raw).ok())
    }

    /// Loads all persisted [`VmRuntime`] manifests sorted by `vm_id`.
    pub fn load_all_vm_runtimes(data_dir: &Path) -> Vec<VmRuntime> {
        let dir = Self::runtime_dir(data_dir);
        let Ok(entries) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut runtimes = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("json")
                && !path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with('.'))
                && let Ok(raw) = std::fs::read_to_string(&path)
                && let Ok(rt) = serde_json::from_str::<VmRuntime>(&raw)
            {
                runtimes.push(rt);
            }
        }
        runtimes.sort_by(|a, b| a.vm_id.as_str().cmp(b.vm_id.as_str()));
        runtimes
    }

    /// Removes a VM's persisted [`VmRuntime`] manifest if it exists.
    pub fn remove_vm_runtime(data_dir: &Path, id: &VmId) -> Result<()> {
        crate::vm::validate_safe_identifier(id.as_str(), "vm_id")?;
        let path = Self::runtime_manifest_path(data_dir, id);
        match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(KukuError::Io(err)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persists_groups_and_instance_order_across_reload() {
        let dir = std::env::temp_dir().join(format!("kuku-groups-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // Missing files degrade to empty defaults instead of erroring.
        assert!(WorkspaceStore::load_groups(&dir).is_empty());
        assert!(WorkspaceStore::load_instance_order(&dir).is_empty());

        let groups = vec![
            VmGroup::new("daily", "日常挂机").with_members(vec![VmId::from("vm-a")]),
            VmGroup::new("farming", "刷本"),
        ];
        WorkspaceStore::save_groups(&dir, &groups).unwrap();

        let order = vec![VmId::from("vm-c"), VmId::from("vm-a")];
        WorkspaceStore::save_instance_order(&dir, &order).unwrap();

        // Reload from disk (the "restart" case).
        assert_eq!(WorkspaceStore::load_groups(&dir), groups);
        assert_eq!(WorkspaceStore::load_instance_order(&dir), order);
        assert!(WorkspaceStore::groups_path(&dir).exists());
        assert!(WorkspaceStore::instance_order_path(&dir).exists());

        let _ = std::fs::remove_dir_all(&dir);
    }
    use crate::input::InputDomainEvent;
    use crate::playback::RecordedEvent;
    use crate::vm::{GraphicsMode, ImageSelection};

    #[test]
    fn persists_and_reloads_settings_vm_configs_and_scripts() {
        let dir = std::env::temp_dir().join(format!("kukuvm-store-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let settings = AppSettings {
            display_backend: "embedded".to_owned(),
            default_cores: 6,
            default_memory_mb: 6144,
            tos_acknowledged: true,
            ..AppSettings::default()
        };
        assert!(!settings.mirror_guest_notifications);
        WorkspaceStore::save_settings(&dir, &settings).unwrap();
        assert_eq!(WorkspaceStore::load_settings(&dir), settings);

        // Legacy settings JSON omitting newer fields must deserialize safely with defaults.
        let legacy = r#"{"schema_version":1,"display_backend":"embedded","shared_dir":null,"default_cores":4,"default_memory_mb":4096,"default_resolution":[1280,720],"default_refresh_rate":144,"active_keymap_package":"com.kukuvm.default","tos_acknowledged":false}"#;
        let parsed: AppSettings = serde_json::from_str(legacy).unwrap();
        assert!(!parsed.mirror_guest_notifications);
        assert_eq!(parsed.close_action, "ask");
        assert!(parsed.display_sharpening);
        assert_eq!(parsed.viewport_cursor, "default");
        assert!(parsed.mcp_enabled);
        assert_eq!(parsed.mcp_port, 17580);
        assert_eq!(parsed.gpu_acceleration_mode, "hardware");
        assert!(parsed.hardware_video_decode);
        assert_eq!(parsed.theme, "dark");

        let cfg = VmConfig {
            id: VmId::from("vm-persist-1"),
            name: "Persist-VM".to_owned(),
            cores: 4,
            memory_mb: 4096,
            resolution: (1920, 1080),
            refresh_rate: 144,
            image: ImageSelection::PlayRoot { android_api: 31 },
            graphics: GraphicsMode::KosmicKrisp,
            root_enabled: true,
            stable_serial: Some(5554),
            window_mode: crate::integration::WindowMode::Auto,
            push_dex_readonly: true,
            root_mode: crate::integration::RootMode::SuOnly,
        };
        WorkspaceStore::save_vm_config(&dir, &cfg).unwrap();
        let loaded_vms = WorkspaceStore::load_all_vm_configs(&dir);
        assert_eq!(loaded_vms, vec![cfg.clone()]);

        let script = AutomationScript {
            schema_version: 1,
            name: "FarmScript".to_owned(),
            source_resolution: (1920, 1080),
            loop_playback: true,
            tos_acknowledged: true,
            step_mode: crate::playback::RecordingStepMode::Precision,
            sync_enabled: false,
            segments: Vec::new(),
            events: vec![RecordedEvent {
                offset_ms: 100,
                event: InputDomainEvent::Tap {
                    slot: 0,
                    x_norm: 0.5,
                    y_norm: 0.5,
                    pressed: true,
                },
            }],
        };
        WorkspaceStore::save_script(&dir, &script).unwrap();
        assert_eq!(WorkspaceStore::list_scripts(&dir), vec![script.clone()]);
        assert_eq!(WorkspaceStore::load_script(&dir, "FarmScript").unwrap(), script);

        WorkspaceStore::remove_vm_config(&dir, &cfg.id).unwrap();
        assert!(WorkspaceStore::load_all_vm_configs(&dir).is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn persists_virtual_locations_and_drops_corrupt_entries() {
        let dir = std::env::temp_dir().join(format!("kukuvm-loc-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let mut map = std::collections::HashMap::new();
        map.insert(
            VmId::from("vm-a"),
            crate::location::LocationSource::Fixed {
                point: crate::location::GeoPoint::with_altitude(39.9042, 116.4074, 43.0),
            },
        );
        map.insert(VmId::from("vm-b"), crate::location::LocationSource::Off);
        WorkspaceStore::save_locations(&dir, &map).unwrap();

        let loaded = WorkspaceStore::load_locations(&dir);
        assert_eq!(loaded.len(), 2);
        assert_eq!(
            loaded[&VmId::from("vm-a")].point().unwrap().longitude,
            116.4074
        );
        assert_eq!(loaded[&VmId::from("vm-b")], crate::location::LocationSource::Off);

        // A hand-edited out-of-range latitude is dropped on load instead of reaching the guest.
        let corrupt = dir.join("locations.json");
        std::fs::write(
            &corrupt,
            r#"{
  "vm-a": { "mode": "fixed", "point": { "latitude": 999.0, "longitude": 0.0, "altitude_m": null } },
  "vm-c": { "mode": "fixed", "point": { "latitude": 1.0, "longitude": 2.0, "altitude_m": null } }
}"#,
        )
        .unwrap();
        let loaded = WorkspaceStore::load_locations(&dir);
        assert!(!loaded.contains_key(&VmId::from("vm-a")), "invalid entry must be dropped");
        assert!(loaded.contains_key(&VmId::from("vm-c")));

        // A missing file is an empty map, not an error.
        let _ = std::fs::remove_dir_all(&dir);
        assert!(WorkspaceStore::load_locations(&dir).is_empty());
    }

    #[test]
    fn migrate_settings_upgrades_v1_partial_and_preserves_unknown_or_future_fields() {
        // Minimal partial v1 JSON omitting almost all fields (including the original 9 fields).
        let partial_v1 = r#"{"schema_version": 1, "default_cores": 8, "tos_acknowledged": true, "legacy_extra_key": "ignored"}"#;
        let migrated = migrate_settings(partial_v1).expect("migrate partial v1");
        assert_eq!(migrated.schema_version, SETTINGS_SCHEMA_VERSION);
        assert_eq!(migrated.default_cores, 8);
        assert!(migrated.tos_acknowledged);
        assert_eq!(migrated.display_backend, "embedded");
        assert_eq!(migrated.default_memory_mb, 4096);
        assert!(migrated.adb_compat_enabled);
        assert!(!migrated.adb_root_default);
        assert!(migrated.owner_autostart_gui);
        assert_eq!(migrated.compat_bin_dir, None);

        // Empty JSON object migrates cleanly to full v2 defaults.
        let from_empty = migrate_settings("{}").expect("migrate empty object");
        assert_eq!(from_empty, AppSettings::default());

        // Future schema versions >= 2 are preserved without downgrading.
        let future = r#"{"schema_version": 5, "adb_root_default": true, "compat_bin_dir": "/tmp/shims"}"#;
        let from_future = migrate_settings(future).expect("migrate future schema");
        assert_eq!(from_future.schema_version, 5);
        assert!(from_future.adb_root_default);
        assert_eq!(from_future.compat_bin_dir.as_deref(), Some("/tmp/shims"));

        // Non-object JSON roots are rejected as CorruptJson.
        assert!(matches!(
            migrate_settings("[1, 2, 3]"),
            Err(SettingsLoadError::CorruptJson { .. })
        ));
        assert!(matches!(
            migrate_settings("null"),
            Err(SettingsLoadError::CorruptJson { .. })
        ));
    }

    #[test]
    fn corrupt_settings_json_is_backed_up_and_never_silently_lost() {
        let dir = std::env::temp_dir().join(format!(
            "kukuvm-corrupt-settings-{}-{}",
            std::process::id(),
            Uuid::new_v4().simple()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // Missing file returns default cleanly without error and migrated == false.
        assert_eq!(
            WorkspaceStore::load_settings_checked(&dir).unwrap(),
            (AppSettings::default(), false)
        );
        assert!(
            !WorkspaceStore::settings_path(&dir).exists(),
            "missing settings.json load must not create file until explicitly saved or migrated"
        );

        // Corrupt JSON triggers `.bak.<ts>` backup and returns SettingsLoadError::CorruptJson.
        let broken_payload = "{ \"schema_version\": 1, \"default_cores\": BROKEN ";
        std::fs::write(WorkspaceStore::settings_path(&dir), broken_payload).unwrap();

        let err = WorkspaceStore::load_settings_checked(&dir).expect_err("must report corrupt");
        match err {
            SettingsLoadError::CorruptJson {
                message,
                backup_path,
            } => {
                assert!(!message.is_empty());
                let bak = backup_path.expect("backup path must be recorded");
                assert!(bak.exists(), "backup file must exist on disk");
                assert_eq!(std::fs::read_to_string(&bak).unwrap(), broken_payload);
            }
            other => panic!("unexpected error variant: {other:?}"),
        }

        // Source-compatible load_settings also backs up corrupt JSON while returning defaults.
        let broken_payload_2 = "not json at all";
        std::fs::write(WorkspaceStore::settings_path(&dir), broken_payload_2).unwrap();
        let fallback = WorkspaceStore::load_settings(&dir);
        assert_eq!(fallback, AppSettings::default());
        let backups: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_str()
                    .is_some_and(|n| n.starts_with("settings.json.bak."))
            })
            .collect();
        assert!(
            backups.len() >= 2,
            "both corrupt loads must leave backup files, got {}",
            backups.len()
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn migrated_v1_settings_persist_once_and_corrupt_backup_is_preserved() {
        let dir = std::env::temp_dir().join(format!(
            "kukuvm-migrate-persist-{}-{}",
            std::process::id(),
            Uuid::new_v4().simple()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // 1) Legacy v1 JSON returns Ok((settings, true)) with schema_version == 2 & v2 defaults.
        let legacy_v1 = r#"{"schema_version":1,"display_backend":"embedded","default_cores":4,"default_memory_mb":4096}"#;
        std::fs::write(WorkspaceStore::settings_path(&dir), legacy_v1).unwrap();

        let (settings, migrated) =
            WorkspaceStore::load_settings_checked(&dir).expect("load legacy v1 settings");
        assert!(migrated, "legacy v1 settings must report migrated == true");
        assert_eq!(settings.schema_version, 2);
        assert!(settings.adb_compat_enabled);
        assert!(!settings.adb_root_default);
        assert!(settings.owner_autostart_gui);
        assert_eq!(settings.compat_bin_dir, None);

        // 2) After save_settings, a second load_settings_checked returns migrated == false,
        //    and on-disk JSON contains schema_version 2 and adb_compat_enabled true.
        WorkspaceStore::save_settings(&dir, &settings).expect("persist migrated settings");
        let persisted_raw =
            std::fs::read_to_string(WorkspaceStore::settings_path(&dir)).unwrap();
        let persisted_json: serde_json::Value = serde_json::from_str(&persisted_raw).unwrap();
        assert_eq!(persisted_json["schema_version"], serde_json::json!(2));
        assert_eq!(persisted_json["adb_compat_enabled"], serde_json::json!(true));
        assert_eq!(persisted_json["adb_root_default"], serde_json::json!(false));
        assert_eq!(persisted_json["owner_autostart_gui"], serde_json::json!(true));
        assert!(persisted_json.get("compat_bin_dir").is_some());

        let (reloaded, reloaded_migrated) =
            WorkspaceStore::load_settings_checked(&dir).expect("reload persisted v2 settings");
        assert!(
            !reloaded_migrated,
            "persisted v2 settings must report migrated == false on subsequent loads"
        );
        assert_eq!(reloaded, settings);

        // 3) Corrupt JSON returns Err(SettingsLoadError::CorruptJson), backs up settings.json.bak.*,
        //    and must NOT overwrite the corrupt backup.
        let corrupt_raw = "{ \"schema_version\": 1, \"adb_compat_enabled\": INVALID ";
        std::fs::write(WorkspaceStore::settings_path(&dir), corrupt_raw).unwrap();

        let err =
            WorkspaceStore::load_settings_checked(&dir).expect_err("corrupt JSON must fail");
        let bak_path = match err {
            SettingsLoadError::CorruptJson {
                message,
                backup_path: Some(bak),
            } => {
                assert!(!message.is_empty());
                bak
            }
            other => panic!("expected CorruptJson with backup_path, got {other:?}"),
        };
        assert!(
            bak_path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("settings.json.bak.")),
            "backup filename must start with settings.json.bak."
        );
        assert_eq!(
            std::fs::read_to_string(&bak_path).unwrap(),
            corrupt_raw,
            "corrupt backup must preserve exact corrupt payload"
        );
        if WorkspaceStore::settings_path(&dir).exists() {
            assert_eq!(
                std::fs::read_to_string(WorkspaceStore::settings_path(&dir)).unwrap(),
                corrupt_raw,
                "corrupt settings.json must never be silently overwritten with defaults"
            );
        }

        // A subsequent corrupt load must create a distinct backup and never overwrite the first.
        let corrupt_raw_second = "[corrupt-array-root]";
        std::fs::write(WorkspaceStore::settings_path(&dir), corrupt_raw_second).unwrap();
        let err_second = WorkspaceStore::load_settings_checked(&dir)
            .expect_err("non-object root must fail as CorruptJson");
        match err_second {
            SettingsLoadError::CorruptJson {
                backup_path: Some(bak_second),
                ..
            } => {
                assert_ne!(bak_second, bak_path);
                assert_eq!(
                    std::fs::read_to_string(&bak_second).unwrap(),
                    corrupt_raw_second
                );
            }
            other => panic!("expected CorruptJson with backup_path, got {other:?}"),
        }
        assert_eq!(
            std::fs::read_to_string(&bak_path).unwrap(),
            corrupt_raw,
            "earlier corrupt backup must remain untouched"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn atomic_write_and_vm_runtime_manifest_roundtrip() {
        use crate::integration::{DisplayMode, OwnerKind, RootMode, VmCapabilities, WindowMode};

        let dir = std::env::temp_dir().join(format!(
            "kukuvm-runtime-store-{}-{}",
            std::process::id(),
            Uuid::new_v4().simple()
        ));
        let _ = std::fs::remove_dir_all(&dir);

        let custom_file = dir.join("nested").join("state.json");
        atomic_write(&custom_file, b"{\"v\":1}").unwrap();
        assert_eq!(std::fs::read_to_string(&custom_file).unwrap(), "{\"v\":1}");
        atomic_write(&custom_file, b"{\"v\":2}").unwrap();
        assert_eq!(std::fs::read_to_string(&custom_file).unwrap(), "{\"v\":2}");
        // Ensure no leftover `.tmp.` sibling files remain.
        let leftover_tmps = std::fs::read_dir(custom_file.parent().unwrap())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_str().is_some_and(|n| n.contains(".tmp.")))
            .count();
        assert_eq!(leftover_tmps, 0);

        let rt_b = VmRuntime {
            vm_id: VmId::from("vm-b"),
            owner_pid: 9001,
            owner_kind: OwnerKind::Headless,
            serial: Some("emulator-5556".to_owned()),
            console_port: Some(5556),
            adb_port: Some(5557),
            grpc_port: Some(8557),
            qmp_socket: Some("/tmp/vm-b.qmp".to_owned()),
            iosurface_socket: Some("/tmp/vm-b.iosurface".to_owned()),
            qemu_pid: Some(9010),
            started_at_ms: 100_000,
            heartbeat_ms: 103_000,
            display: DisplayMode::Headless,
            window_hidden: false,
            root_mode: RootMode::AdbdRoot,
            capabilities: Some(VmCapabilities {
                adb: true,
                su: true,
                adb_root: true,
                root_mode: RootMode::AdbdRoot,
                ptrace_ok: Some(true),
                selinux: Some("Enforcing".to_owned()),
                dynamic_code_loading: true,
                injection_ok: Some(true),
                reason: None,
                window: WindowMode::Hidden,
                android_api: 35,
                abi: Some("arm64-v8a".to_owned()),
            }),
            capabilities_cached_at_ms: Some(102_000),
        };
        let rt_a = VmRuntime {
            vm_id: VmId::from("vm-a"),
            serial: Some("emulator-5554".to_owned()),
            console_port: Some(5554),
            adb_port: Some(5555),
            ..rt_b.clone()
        };

        WorkspaceStore::save_vm_runtime(&dir, &rt_b).unwrap();
        WorkspaceStore::save_vm_runtime(&dir, &rt_a).unwrap();

        assert_eq!(
            WorkspaceStore::load_vm_runtime(&dir, &VmId::from("vm-a")),
            Some(rt_a.clone())
        );
        let all = WorkspaceStore::load_all_vm_runtimes(&dir);
        assert_eq!(all, vec![rt_a.clone(), rt_b.clone()]);

        WorkspaceStore::remove_vm_runtime(&dir, &VmId::from("vm-a")).unwrap();
        // Removing twice is idempotent.
        WorkspaceStore::remove_vm_runtime(&dir, &VmId::from("vm-a")).unwrap();
        assert_eq!(WorkspaceStore::load_vm_runtime(&dir, &VmId::from("vm-a")), None);
        assert_eq!(WorkspaceStore::load_all_vm_runtimes(&dir), vec![rt_b]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn normalizes_os_locale_tags_to_canonical_ten_languages_with_english_fallback() {
        assert_eq!(normalize_supported_language("en"), "en");
        assert_eq!(normalize_supported_language("en-US"), "en");
        assert_eq!(normalize_supported_language("en_GB"), "en");
        assert_eq!(normalize_supported_language("zh"), "zh-CN");
        assert_eq!(normalize_supported_language("zh-CN"), "zh-CN");
        assert_eq!(normalize_supported_language("zh_SG"), "zh-CN");
        assert_eq!(normalize_supported_language("zh-Hans-CN"), "zh-CN");
        assert_eq!(normalize_supported_language("cn"), "zh-CN");
        assert_eq!(normalize_supported_language("zh-TW"), "zh-TW");
        assert_eq!(normalize_supported_language("zh-HK"), "zh-TW");
        assert_eq!(normalize_supported_language("zh_MO"), "zh-TW");
        assert_eq!(normalize_supported_language("zh-Hant"), "zh-TW");
        assert_eq!(normalize_supported_language("zh-Hant-TW"), "zh-TW");
        assert_eq!(normalize_supported_language("ja"), "ja");
        assert_eq!(normalize_supported_language("ja-JP"), "ja");
        assert_eq!(normalize_supported_language("es"), "es");
        assert_eq!(normalize_supported_language("es-MX"), "es");
        assert_eq!(normalize_supported_language("de"), "de");
        assert_eq!(normalize_supported_language("de-DE"), "de");
        assert_eq!(normalize_supported_language("pt"), "pt-BR");
        assert_eq!(normalize_supported_language("pt-PT"), "pt-BR");
        assert_eq!(normalize_supported_language("pt_BR"), "pt-BR");
        assert_eq!(normalize_supported_language("ru"), "ru");
        assert_eq!(normalize_supported_language("ru-RU"), "ru");
        assert_eq!(normalize_supported_language("ko"), "ko");
        assert_eq!(normalize_supported_language("ko-KR"), "ko");
        assert_eq!(normalize_supported_language("fr"), "fr");
        assert_eq!(normalize_supported_language("fr-CA"), "fr");
        // Unsupported/empty tags fall back strictly to English ("en")
        assert_eq!(normalize_supported_language("it"), "en");
        assert_eq!(normalize_supported_language("it-IT"), "en");
        assert_eq!(normalize_supported_language("hi"), "en");
        assert_eq!(normalize_supported_language("hi-IN"), "en");
        assert_eq!(normalize_supported_language("ar-SA"), "en");
        assert_eq!(normalize_supported_language(""), "en");
    }
}
