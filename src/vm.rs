use std::fmt;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::{KukuError, Result};
use crate::integration::{ADB_CONSOLE_PORT_MAX, ADB_CONSOLE_PORT_MIN, RootMode, WindowMode};

fn default_true_bool() -> bool {
    true
}

/// Minimum allowed vCPU cores per VM instance.
pub const MIN_CORES: u8 = 4;
/// Maximum allowed vCPU cores per VM instance.
pub const MAX_CORES: u8 = 8;

/// Minimum allowed guest memory in MiB.
pub const MIN_MEMORY_MB: u32 = 2048;
/// Maximum allowed guest memory in MiB.
pub const MAX_MEMORY_MB: u32 = 8192;

/// Default display resolution (width, height).
pub const DEFAULT_RESOLUTION: (u32, u32) = (1920, 1080);
/// Default display refresh rate in Hz.
pub const DEFAULT_REFRESH_RATE: u32 = 60;
/// Maximum display refresh rate written to EDID in Hz.
pub const MAX_REFRESH_RATE: u32 = 144;

/// Minimum Android API level supported by the `rootAVD` Magisk ramdisk patcher (API 29 / Android 10+).
/// API 28 (Android 9 Pie) is explicitly unsupported (`docs/07-ROOT-COMPATIBILITY-MATRIX.md`).
pub const MIN_ROOTAVD_ANDROID_API: u32 = 29;

/// Strongly-typed virtual machine identifier.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct VmId(pub String);

impl VmId {
    /// Generates a new random UUIDv4-based `VmId`.
    pub fn new() -> Self {
        Self(Uuid::new_v4().to_string())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Default for VmId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for VmId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<String> for VmId {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl From<&str> for VmId {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

/// System image strategy for the Android guest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "strategy", rename_all = "snake_case")]
pub enum ImageSelection {
    /// Google Play Store ARM64 image + Magisk root injected via `rootAVD` ramdisk patching.
    PlayRoot { android_api: u32 },
    /// Pure AOSP ARM64 userdebug image without Google Play (supports standard `adb root`).
    PureAosp { android_api: u32 },
}

impl ImageSelection {
    pub fn android_api(&self) -> u32 {
        match self {
            Self::PlayRoot { android_api } | Self::PureAosp { android_api } => *android_api,
        }
    }

    pub fn is_play_root(&self) -> bool {
        matches!(self, Self::PlayRoot { .. })
    }
}

/// Host graphics translation mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum GraphicsMode {
    /// GLES 3.2 -> virglrenderer -> ANGLE (Vulkan) -> KosmicKrisp -> Metal 4.
    /// **P4+ exploration only** (`docs/00-ARCHITECTURE.md` §1.1): the first release runs on
    /// `android_sdk_metal` (Android Emulator → gfxstream → Metal), and this variant is retained as the
    /// historical selection value so persisted configs keep deserializing.
    #[default]
    KosmicKrisp,
}

/// Complete domain configuration for a KuKuVM virtual machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VmConfig {
    pub id: VmId,
    pub name: String,
    /// vCPU core count: 4..=8, must not exceed host performance core count.
    pub cores: u8,
    /// Guest RAM in MiB: 2048..=8192.
    pub memory_mb: u32,
    /// Display resolution `(width, height)`, defaults to `(1920, 1080)`.
    pub resolution: (u32, u32),
    /// Display refresh rate written into virtio-gpu EDID, up to 144 Hz.
    pub refresh_rate: u32,
    /// Guest system image selection strategy.
    pub image: ImageSelection,
    /// Graphics backend mode (`KosmicKrisp`).
    pub graphics: GraphicsMode,
    /// Whether Magisk root via `rootAVD` ramdisk patching is enabled.
    /// Supported on `ImageSelection::PlayRoot` and on `ImageSelection::PureAosp` for API 29+.
    pub root_enabled: bool,
    /// Optional pinned Android Emulator console port (`5554..=5682`, even; `adb` listens on `port + 1`).
    /// `None` uses sticky historical port allocation (`docs/17` §ADR-2).
    #[serde(default)]
    pub stable_serial: Option<u16>,
    /// Host window visibility policy (`Auto` / `Visible` / `Hidden`; `docs/17` §ADR-4).
    #[serde(default)]
    pub window_mode: WindowMode,
    /// Automatically sets pushed `.dex`/`.apk`/`.jar` files to read-only `0444` for Android 14+ ART (`docs/17` §ADR-5).
    #[serde(default = "default_true_bool")]
    pub push_dex_readonly: bool,
    /// Per-instance root exposure policy (`SuOnly` default / `AdbdRoot` / `Auto`; `docs/17` §ADR-3).
    #[serde(default)]
    pub root_mode: RootMode,
}

/// Validates an identifier used as a filename stem or VM ID against path traversal and control bytes.
pub fn validate_safe_identifier(raw: &str, kind: &str) -> Result<()> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 128 {
        return Err(KukuError::InvalidConfig(format!(
            "{kind} must be 1..=128 characters"
        )));
    }
    if trimmed.starts_with('.')
        || trimmed.contains("..")
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.bytes().any(|b| b < 0x20 || b == 0x7f)
    {
        return Err(KukuError::InvalidConfig(format!(
            "{kind} contains unsafe path characters: {trimmed:?}"
        )));
    }
    Ok(())
}

impl VmConfig {
    /// Validates all domain constraints on this VM configuration (`docs/01-CRATE-CONTRACTS.md` & `docs/07-ROOT-COMPATIBILITY-MATRIX.md`).
    pub fn validate(&self) -> Result<()> {
        validate_safe_identifier(self.id.as_str(), "vm_id")?;

        if self.name.trim().is_empty() {
            return Err(KukuError::InvalidConfig(
                "VM name must not be empty".to_owned(),
            ));
        }

        if !(MIN_CORES..=MAX_CORES).contains(&self.cores) {
            return Err(KukuError::InvalidConfig(format!(
                "cores must be between {MIN_CORES} and {MAX_CORES}, got {}",
                self.cores
            )));
        }

        if !(MIN_MEMORY_MB..=MAX_MEMORY_MB).contains(&self.memory_mb) {
            return Err(KukuError::InvalidConfig(format!(
                "memory_mb must be between {MIN_MEMORY_MB} and {MAX_MEMORY_MB}, got {}",
                self.memory_mb
            )));
        }

        if self.resolution.0 == 0 || self.resolution.1 == 0 {
            return Err(KukuError::InvalidConfig(format!(
                "resolution dimensions must be non-zero, got {:?}",
                self.resolution
            )));
        }

        if self.refresh_rate == 0 || self.refresh_rate > MAX_REFRESH_RATE {
            return Err(KukuError::InvalidConfig(format!(
                "refresh_rate must be between 1 and {MAX_REFRESH_RATE} Hz, got {}",
                self.refresh_rate
            )));
        }

        if self.root_enabled && self.image.android_api() < MIN_ROOTAVD_ANDROID_API {
            return Err(KukuError::RootIncompatible(format!(
                "Android API {} is not supported by rootAVD ramdisk patching (minimum supported is API {MIN_ROOTAVD_ANDROID_API})",
                self.image.android_api()
            )));
        }

        if let ImageSelection::PlayRoot { android_api } = self.image
            && android_api < MIN_ROOTAVD_ANDROID_API {
                return Err(KukuError::RootIncompatible(format!(
                    "Android API {android_api} is not supported by rootAVD ramdisk patching (minimum supported is API {MIN_ROOTAVD_ANDROID_API})"
                )));
            }

        if let Some(port) = self.stable_serial
            && (!(ADB_CONSOLE_PORT_MIN..=ADB_CONSOLE_PORT_MAX).contains(&port)
                || !port.is_multiple_of(2))
        {
            return Err(KukuError::InvalidConfig(format!(
                "stable_serial must be an even console port in {ADB_CONSOLE_PORT_MIN}..={ADB_CONSOLE_PORT_MAX}, got {port}"
            )));
        }

        if matches!(self.image, ImageSelection::PlayRoot { .. })
            && !self.root_enabled
            && self.root_mode == RootMode::AdbdRoot
        {
            return Err(KukuError::RootIncompatible(
                "PlayRoot images require root_enabled=true when root_mode is adbd_root".to_owned(),
            ));
        }

        Ok(())
    }
}

/// Runtime filesystem paths required when launching a QEMU instance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimePaths {
    /// Path to the QMP Unix domain socket for low-latency control & multitouch events.
    pub qmp_socket: String,
    /// Optional path to the guest ARM64 kernel (`kernel-ranchu`). Required by QEMU when passing `-initrd`.
    pub kernel_image: Option<PathBuf>,
    /// Optional kernel command-line arguments (`-append`).
    pub kernel_cmdline: Option<String>,
    /// Path to the shared read-only guest `system.img`.
    pub system_image: Option<PathBuf>,
    /// Optional path to the shared read-only guest `vendor.img`.
    pub vendor_image: Option<PathBuf>,
    /// Path to the shared read-only guest `ramdisk.img` (or `ramdisk-magisk.img` under `PlayRoot`).
    pub ramdisk_image: Option<PathBuf>,
    /// Path to the per-instance isolated writable `userdata.img` (`data_dir/instances/<vm-id>/userdata.img`).
    pub userdata_image: Option<PathBuf>,
    /// Optional per-instance writable `metadata` partition image (`encryptionkey.img` copy for Ranchu `a003c00`).
    pub metadata_image: Option<PathBuf>,
    /// Optional host path for guest serial console output (`-serial file:<path>`).
    pub serial_log: Option<PathBuf>,
    /// When true, places `system.img` and `metadata_image` on `virtio-blk-device` (MMIO `a003e00`/`a003c00`)
    /// so Android Ranchu `first_stage_mount` finds `/metadata` while `userdata.img` lands on `/dev/block/vdc`.
    pub use_ranchu_mmio_layout: bool,
    /// Directory containing `libkosmickrisp_icd.json`.
    pub icd_dir: Option<PathBuf>,
    /// Optional host folder mounted via `virtio-9p-pci` (`mount_tag=kuku_share`) for L5 zero-ADB disk sharing.
    pub shared_dir: Option<PathBuf>,
}

impl RuntimePaths {
    pub fn with_qmp_socket(qmp_socket: impl Into<String>) -> Self {
        Self {
            qmp_socket: qmp_socket.into(),
            kernel_image: None,
            kernel_cmdline: None,
            system_image: None,
            vendor_image: None,
            ramdisk_image: None,
            userdata_image: None,
            metadata_image: None,
            serial_log: None,
            use_ranchu_mmio_layout: false,
            icd_dir: None,
            shared_dir: None,
        }
    }
}

/// Output artifact paths produced by `kuku-image::ImageProvisioner`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProvisionedImage {
    pub system: PathBuf,
    pub ramdisk: PathBuf,
    pub userdata: PathBuf,
}

/// Event payload emitted during image download and `rootAVD` patching.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProvisionProgress {
    pub stage: String,
    pub percent: u8,
    pub message: String,
}

/// Lifecycle state of a managed VM instance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VmStatus {
    Stopped,
    Starting,
    Running,
    Stopping,
    Failed { reason: String },
}

impl fmt::Display for VmStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stopped => f.write_str("stopped"),
            Self::Starting => f.write_str("starting"),
            Self::Running => f.write_str("running"),
            Self::Stopping => f.write_str("stopping"),
            Self::Failed { reason } => write!(f, "failed ({reason})"),
        }
    }
}

/// Lightweight summary projection for UI instance listing (`list_vms`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VmSummary {
    pub id: VmId,
    pub name: String,
    pub status: VmStatus,
    pub cores: u8,
    pub memory_mb: u32,
    pub resolution: (u32, u32),
    pub refresh_rate: u32,
    pub image: ImageSelection,
    pub root_enabled: bool,
    pub is_primary: bool,
    /// Effective render frame cap (`None` = uncapped); `docs/03` G1.
    pub frame_cap: Option<u32>,
    /// Unix timestamp in milliseconds when the VM entered running state (`None` when stopped).
    #[serde(default)]
    pub started_at_ms: Option<u64>,
    #[serde(default)]
    pub stable_serial: Option<u16>,
    #[serde(default)]
    pub window_mode: WindowMode,
    #[serde(default = "default_true_bool")]
    pub push_dex_readonly: bool,
    #[serde(default)]
    pub root_mode: RootMode,
    #[serde(default)]
    pub is_adopted: bool,
    /// Live loopback ADB TCP port (`5555`, `5557`, ...) when the VM is running.
    #[serde(default)]
    pub adb_port: Option<u16>,
    /// Live Emulator ADB device serial (`"emulator-5554"`, `"emulator-5556"`, ...) when running.
    #[serde(default)]
    pub adb_serial: Option<String>,
    /// Live opt-in LAN ADB TCP forwarder port (`0.0.0.0:<lan_adb_port>`) when `lan_adb_enabled` is active.
    #[serde(default)]
    pub lan_adb_port: Option<u16>,
}

impl VmSummary {
    pub fn from_config_and_status(cfg: &VmConfig, status: VmStatus, is_primary: bool) -> Self {
        Self {
            id: cfg.id.clone(),
            name: cfg.name.clone(),
            status,
            cores: cfg.cores,
            memory_mb: cfg.memory_mb,
            resolution: cfg.resolution,
            refresh_rate: cfg.refresh_rate,
            image: cfg.image.clone(),
            root_enabled: cfg.root_enabled,
            is_primary,
            // Effective frame cap; filled in by `VmManager::list` (`docs/03` G1).
            frame_cap: None,
            started_at_ms: None,
            stable_serial: cfg.stable_serial,
            window_mode: cfg.window_mode,
            push_dex_readonly: cfg.push_dex_readonly,
            root_mode: cfg.root_mode,
            is_adopted: false,
            adb_port: None,
            adb_serial: None,
            lan_adb_port: None,
        }
    }
}

/// Partial configuration update applied to many instances at once
/// (`docs/03-DELIVERY-ROADMAP.md` G2 `batch_update_config`).
///
/// Every field is optional: `None` leaves the instance's current value untouched. `id` and `image`
/// are intentionally absent — switching an image selection requires a fresh provision pipeline and
/// is not a batch operation. The merged config must still pass [`VmConfig::validate`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VmConfigPatch {
    /// New display name.
    pub name: Option<String>,
    /// New vCPU core count.
    pub cores: Option<u8>,
    /// New guest RAM in MiB.
    pub memory_mb: Option<u32>,
    /// New display resolution `(width, height)`.
    pub resolution: Option<(u32, u32)>,
    /// New display refresh rate in Hz.
    pub refresh_rate: Option<u32>,
    /// New Magisk root intent.
    pub root_enabled: Option<bool>,
    /// New pinned Android Emulator console port (`5554..=5682`, even; `Some(0)` clears it).
    #[serde(default)]
    pub stable_serial: Option<u16>,
    /// Explicitly clears `stable_serial` back to `None` (automatic sticky port).
    #[serde(default)]
    pub clear_stable_serial: bool,
    /// New host window visibility mode.
    #[serde(default)]
    pub window_mode: Option<WindowMode>,
    /// New Android 14+ read-only dex push policy.
    #[serde(default)]
    pub push_dex_readonly: Option<bool>,
    /// New per-instance root mode (`SuOnly` / `AdbdRoot` / `Auto`).
    #[serde(default)]
    pub root_mode: Option<RootMode>,
}

impl VmConfigPatch {
    /// Returns `true` when the patch carries no changes at all.
    pub fn is_empty(&self) -> bool {
        self.name.is_none()
            && self.cores.is_none()
            && self.memory_mb.is_none()
            && self.resolution.is_none()
            && self.refresh_rate.is_none()
            && self.root_enabled.is_none()
            && self.stable_serial.is_none()
            && !self.clear_stable_serial
            && self.window_mode.is_none()
            && self.push_dex_readonly.is_none()
            && self.root_mode.is_none()
    }

    /// Returns a patched copy of `cfg`.
    ///
    /// Validation is deliberately left to the caller so a batch operation can report per-instance
    /// errors instead of aborting the whole batch.
    pub fn apply_to(&self, cfg: &VmConfig) -> VmConfig {
        let mut next = cfg.clone();
        if let Some(name) = &self.name {
            next.name = name.clone();
        }
        if let Some(cores) = self.cores {
            next.cores = cores;
        }
        if let Some(memory_mb) = self.memory_mb {
            next.memory_mb = memory_mb;
        }
        if let Some(resolution) = self.resolution {
            next.resolution = resolution;
        }
        if let Some(refresh_rate) = self.refresh_rate {
            next.refresh_rate = refresh_rate;
        }
        if let Some(root_enabled) = self.root_enabled {
            next.root_enabled = root_enabled;
        }
        if self.clear_stable_serial || self.stable_serial == Some(0) {
            next.stable_serial = None;
        } else if let Some(port) = self.stable_serial {
            next.stable_serial = Some(port);
        }
        if let Some(window_mode) = self.window_mode {
            next.window_mode = window_mode;
        }
        if let Some(push_dex_readonly) = self.push_dex_readonly {
            next.push_dex_readonly = push_dex_readonly;
        }
        if let Some(root_mode) = self.root_mode {
            next.root_mode = root_mode;
        }
        next
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_valid_config() -> VmConfig {
        VmConfig {
            id: VmId::from("vm-test-01"),
            name: "Arknights-144Hz".to_owned(),
            cores: 6,
            memory_mb: 4096,
            resolution: DEFAULT_RESOLUTION,
            refresh_rate: 120,
            image: ImageSelection::PlayRoot { android_api: 35 },
            graphics: GraphicsMode::KosmicKrisp,
            root_enabled: true,
            stable_serial: None,
            window_mode: WindowMode::Auto,
            push_dex_readonly: true,
            root_mode: RootMode::SuOnly,
        }
    }

    #[test]
    fn valid_play_root_config_passes() {
        let cfg = sample_valid_config();
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn rejects_out_of_range_cores() {
        let mut cfg = sample_valid_config();
        cfg.cores = 2;
        assert!(cfg.validate().is_err());
        cfg.cores = 12;
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn rejects_out_of_range_memory() {
        let mut cfg = sample_valid_config();
        cfg.memory_mb = 1024;
        assert!(cfg.validate().is_err());
        cfg.memory_mb = 16384;
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn rejects_refresh_rate_above_144() {
        let mut cfg = sample_valid_config();
        cfg.refresh_rate = 165;
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn allows_root_toggle_on_pure_aosp_lite_api_29_plus_and_rejects_api_28() {
        let mut cfg = sample_valid_config();
        cfg.image = ImageSelection::PureAosp { android_api: 32 };
        cfg.root_enabled = true;
        assert!(cfg.validate().is_ok());

        cfg.root_enabled = false;
        assert!(cfg.validate().is_ok());

        cfg.image = ImageSelection::PureAosp { android_api: 28 };
        cfg.root_enabled = true;
        assert!(matches!(cfg.validate(), Err(KukuError::RootIncompatible(_))));
    }

    #[test]
    fn rejects_api_28_play_root_upfront() {
        let mut cfg = sample_valid_config();
        cfg.image = ImageSelection::PlayRoot { android_api: 28 };
        let err = cfg.validate().unwrap_err();
        assert!(matches!(err, KukuError::RootIncompatible(_)));
    }

    #[test]
    fn stable_serial_accepts_even_console_ports_and_rejects_odd_or_out_of_bounds() {
        let mut cfg = sample_valid_config();
        for valid in [5554u16, 5556, 5584, 5682] {
            cfg.stable_serial = Some(valid);
            assert!(cfg.validate().is_ok(), "port {valid} must be valid");
        }

        for invalid in [0u16, 1024, 5552, 5555, 5557, 5683, 5684, 65534] {
            cfg.stable_serial = Some(invalid);
            let err = cfg.validate().unwrap_err();
            assert!(
                matches!(err, KukuError::InvalidConfig(_)),
                "port {invalid} must fail with InvalidConfig, got {err:?}"
            );
            assert_eq!(err.error_code(), "invalid_config");
        }
    }

    #[test]
    fn play_root_requires_root_enabled_when_root_mode_is_adbd_root() {
        let mut cfg = sample_valid_config();
        cfg.image = ImageSelection::PlayRoot { android_api: 35 };
        cfg.root_enabled = false;
        cfg.root_mode = RootMode::AdbdRoot;
        let err = cfg.validate().unwrap_err();
        assert!(matches!(err, KukuError::RootIncompatible(_)));
        assert_eq!(err.error_code(), "root_incompatible");

        // Enabling Magisk root makes AdbdRoot valid on PlayRoot.
        cfg.root_enabled = true;
        assert!(cfg.validate().is_ok());

        // PureAosp userdebug supports native adb root even without Magisk ramdisk patching.
        cfg.image = ImageSelection::PureAosp { android_api: 35 };
        cfg.root_enabled = false;
        cfg.root_mode = RootMode::AdbdRoot;
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn legacy_vm_config_deserializes_new_fields_with_safe_defaults_and_patch_roundtrips() {
        let legacy_json = r#"{
            "id": "vm-legacy-1",
            "name": "Legacy",
            "cores": 4,
            "memory_mb": 4096,
            "resolution": [1920, 1080],
            "refresh_rate": 60,
            "image": { "strategy": "play_root", "android_api": 35 },
            "graphics": "kosmic_krisp",
            "root_enabled": true
        }"#;
        let cfg: VmConfig = serde_json::from_str(legacy_json).expect("deserialize legacy VmConfig");
        assert_eq!(cfg.stable_serial, None);
        assert_eq!(cfg.window_mode, WindowMode::Auto);
        assert!(cfg.push_dex_readonly);
        assert_eq!(cfg.root_mode, RootMode::SuOnly);

        let patch = VmConfigPatch {
            stable_serial: Some(5556),
            window_mode: Some(WindowMode::Hidden),
            push_dex_readonly: Some(false),
            root_mode: Some(RootMode::AdbdRoot),
            ..Default::default()
        };
        assert!(!patch.is_empty());
        let patched = patch.apply_to(&cfg);
        assert_eq!(patched.stable_serial, Some(5556));
        assert_eq!(patched.window_mode, WindowMode::Hidden);
        assert!(!patched.push_dex_readonly);
        assert_eq!(patched.root_mode, RootMode::AdbdRoot);

        let clear_patch = VmConfigPatch {
            clear_stable_serial: true,
            ..Default::default()
        };
        assert!(!clear_patch.is_empty());
        assert_eq!(clear_patch.apply_to(&patched).stable_serial, None);

        let zero_patch = VmConfigPatch {
            stable_serial: Some(0),
            ..Default::default()
        };
        assert_eq!(zero_patch.apply_to(&patched).stable_serial, None);
    }
}
