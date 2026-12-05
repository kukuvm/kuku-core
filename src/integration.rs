//! External integration surface: adb endpoint discovery, root-mode policy, cross-process
//! `VmRuntime` manifest, capability probing snapshots, and `doctor` diagnostic contracts.
//!
//! Architectural boundary (`docs/00-ARCHITECTURE.md` §1.1, `docs/03-DELIVERY-ROADMAP.md` G6,
//! `docs/17-ADB-COMPAT-AND-EXTERNAL-SCRIPT-CONTRACT.md` §4–§6):
//! this module is **pure domain data**. It never spawns `adb`, touches `libc::flock`, or inspects
//! host processes; all subprocess and OS lock work lives in `kuku_qemu` (禁令 2: Tauri commands
//! must not touch `std::process::Command`).
//!
//! Red lines honoured here:
//! - Exposing an adb endpoint does **not** make `adb shell input` a sanctioned input path — KuKuVM's
//!   own touch/key path stays 100% gRPC/QMP (禁令 3). External programs are responsible for their own use.
//! - ADR-3 (`docs/17` §5, revised 禁令 5): `RootMode::SuOnly` is the strict default so shared
//!   `ramdisk-magisk.img` stays 100% pristine (`ro.debuggable=0`, `ro.build.type=user`) for Play Integrity;
//!   `adbd` root escalation is only permitted when an instance explicitly opts into
//!   `RootMode::AdbdRoot` or `RootMode::Auto` via transient in-memory Magisk property overrides.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::error::{KukuError, Result};
use crate::vm::VmId;

/// Default loopback host used by the Android Emulator's adb daemon.
pub const ADB_LOOPBACK_HOST: &str = "127.0.0.1";

/// Console port the Emulator allocates first (its adb daemon listens on `console + 1`).
pub const ADB_CONSOLE_PORT_BASE: u16 = 5554;

/// Minimum legal Android Emulator console port (even port; adb listens on `console + 1`; `docs/17` §ADR-2).
pub const ADB_CONSOLE_PORT_MIN: u16 = 5554;

/// Maximum legal Android Emulator console port (`docs/17` §ADR-2).
pub const ADB_CONSOLE_PORT_MAX: u16 = 5682;

/// Heartbeat staleness threshold in milliseconds for persisted [`VmRuntime`] manifests (`docs/17` §ADR-1).
pub const RUNTIME_HEARTBEAT_TIMEOUT_MS: u64 = 10_000;

/// Process role holding the workspace owner lock or owning a running VM (`docs/17` §ADR-1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OwnerKind {
    Gui,
    Headless,
    Cli,
}

impl OwnerKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Gui => "gui",
            Self::Headless => "headless",
            Self::Cli => "cli",
        }
    }
}

impl fmt::Display for OwnerKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Effective host presentation mode of a running VM instance (`docs/17` §ADR-1 & §ADR-4).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DisplayMode {
    #[default]
    Windowed,
    Headless,
}

impl DisplayMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Windowed => "windowed",
            Self::Headless => "headless",
        }
    }
}

/// Configured host window visibility policy for an instance (`docs/17` §ADR-4).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowMode {
    #[default]
    Auto,
    Visible,
    Hidden,
}

impl WindowMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Visible => "visible",
            Self::Hidden => "hidden",
        }
    }
}

/// Per-instance root exposure policy (`docs/17` §ADR-3).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RootMode {
    #[default]
    SuOnly,
    AdbdRoot,
    Auto,
}

impl RootMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::SuOnly => "su_only",
            Self::AdbdRoot => "adbd_root",
            Self::Auto => "auto",
        }
    }
}

/// Structured reason why `adb root` (`adbd` uid=0 escalation) failed or was denied (`docs/17` §ADR-3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdbRootFailure {
    NotDebuggable,
    RootDisabledInConfig,
    PlayIntegrityBlocked,
    TransportError(String),
}

impl fmt::Display for AdbRootFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotDebuggable => f.write_str(
                "guest adbd cannot run as root in production user builds without Magisk escalation",
            ),
            Self::RootDisabledInConfig => f.write_str(
                "root_enabled is false in VM configuration; enable Magisk Root and set root_mode to adbd_root or auto",
            ),
            Self::PlayIntegrityBlocked => f.write_str(
                "adb root is blocked by root_mode=su_only to preserve Play Integrity; opt in to root_mode=adbd_root or auto if needed",
            ),
            Self::TransportError(msg) => write!(f, "adb transport error: {msg}"),
        }
    }
}

/// Cross-process runtime manifest persisted at `data_dir/runtime/<vm_id>.json` (`docs/17` §ADR-1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VmRuntime {
    pub vm_id: VmId,
    pub owner_pid: u32,
    pub owner_kind: OwnerKind,
    #[serde(default)]
    pub serial: Option<String>,
    #[serde(default)]
    pub console_port: Option<u16>,
    #[serde(default)]
    pub adb_port: Option<u16>,
    #[serde(default)]
    pub grpc_port: Option<u16>,
    #[serde(default)]
    pub qmp_socket: Option<String>,
    #[serde(default)]
    pub iosurface_socket: Option<String>,
    #[serde(default)]
    pub qemu_pid: Option<u32>,
    pub started_at_ms: u64,
    pub heartbeat_ms: u64,
    #[serde(default)]
    pub display: DisplayMode,
    /// `true` when the host window was hidden via `hide_vm_window` while keeping rendering active (`docs/17` §ADR-4).
    #[serde(default)]
    pub window_hidden: bool,
    #[serde(default)]
    pub root_mode: RootMode,
    #[serde(default)]
    pub capabilities: Option<VmCapabilities>,
    #[serde(default)]
    pub capabilities_cached_at_ms: Option<u64>,
}

impl VmRuntime {
    /// Returns `true` when `now_ms - heartbeat_ms` exceeds [`RUNTIME_HEARTBEAT_TIMEOUT_MS`].
    pub fn is_heartbeat_stale(&self, now_ms: u64) -> bool {
        now_ms.saturating_sub(self.heartbeat_ms) > RUNTIME_HEARTBEAT_TIMEOUT_MS
    }
}

/// Read-only guest and host capability snapshot for external script preflight (`docs/17` §ADR-6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VmCapabilities {
    pub adb: bool,
    pub su: bool,
    pub adb_root: bool,
    pub root_mode: RootMode,
    #[serde(default)]
    pub ptrace_ok: Option<bool>,
    #[serde(default)]
    pub selinux: Option<String>,
    pub dynamic_code_loading: bool,
    #[serde(default)]
    pub injection_ok: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub reason: Option<String>,
    pub window: WindowMode,
    pub android_api: u32,
    #[serde(default)]
    pub abi: Option<String>,
}

/// Single diagnostic check inside a [`DoctorReport`] (`docs/17` §ADR-6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoctorCheck {
    pub id: String,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub policy: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub hint: Option<String>,
}

/// Machine-readable compatibility diagnostic report for host and instance checks (`docs/17` §ADR-6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoctorReport {
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub vm_id: Option<VmId>,
    pub ok: bool,
    pub checks: Vec<DoctorCheck>,
}

/// Single-owner workspace lock status report (`docs/17` §ADR-1 & §7.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnerStatusReport {
    pub owner: String,
    #[serde(default)]
    pub pid: Option<u32>,
    #[serde(default)]
    pub since_ms: Option<u64>,
    pub vm_count: usize,
    pub attach_only: bool,
}

/// Where an external program can reach a running instance's adb daemon.
///
/// Produced by [`AdbEndpoint::from_serial`]; mirrors the value `probe_host_environment` and the
/// Tauri `get_adb_endpoint` command report so third-party tooling can `adb connect` without guessing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdbEndpoint {
    /// Emulator device serial, e.g. `emulator-5554`.
    pub serial: String,
    /// Host to connect to. The Emulator binds its adb daemon to loopback only.
    pub host: String,
    /// TCP port of the adb daemon (console port + 1).
    pub port: u16,
}

impl AdbEndpoint {
    /// Derives the endpoint from an Emulator serial (`emulator-<console_port>`).
    ///
    /// Returns `None` for serials that do not follow the Emulator convention (e.g. a USB device
    /// id), because such serials have no TCP endpoint to advertise.
    pub fn from_serial(serial: &str) -> Option<Self> {
        let console_port: u16 = serial.strip_prefix("emulator-")?.parse().ok()?;
        Some(Self {
            serial: serial.to_owned(),
            host: ADB_LOOPBACK_HOST.to_owned(),
            port: console_port.checked_add(1)?,
        })
    }

    /// `host:port` target suitable for `adb connect`.
    pub fn connect_target(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }

    /// Ready-to-run `adb connect` command for the UI / third-party tooling.
    pub fn connect_command(&self) -> String {
        format!("adb connect {}", self.connect_target())
    }
}

/// Magisk/root availability observed inside the guest.
///
/// `su_available` is the only field that reflects a real probe; the others are context for the UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RootStatus {
    /// Whether `VmConfig.root_enabled` asked for the `rootAVD` Magisk pipeline.
    pub root_enabled_in_config: bool,
    /// `su` binary resolved inside the guest (`command -v su`).
    pub su_available: bool,
    /// `magisk` binary resolved inside the guest (`command -v magisk`).
    pub magisk_present: bool,
    /// Human-readable detail when probing failed or root is unavailable.
    pub detail: Option<String>,
}

impl RootStatus {
    /// Builds a status for an instance whose config never enabled root.
    pub fn disabled() -> Self {
        Self {
            root_enabled_in_config: false,
            su_available: false,
            magisk_present: false,
            detail: Some(
                "root_enabled=false: Play image uses a user build; enable Magisk Root in VM Developer settings first."
                    .to_owned(),
            ),
        }
    }

    /// Returns an error unless `su` is actually usable inside the guest.
    ///
    /// Used by the root-shell command so a missing Magisk patch fails fast with a readable message
    /// instead of a bare `adb` failure.
    pub fn require_su(&self) -> Result<()> {
        if self.su_available {
            return Ok(());
        }
        Err(KukuError::RootIncompatible(
            self.detail
                .clone()
                .unwrap_or_else(|| "guest does not expose `su`; root is not available".to_owned()),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derives_endpoint_from_emulator_serial() {
        let ep = AdbEndpoint::from_serial("emulator-5554").expect("endpoint");
        assert_eq!(ep.host, ADB_LOOPBACK_HOST);
        assert_eq!(ep.port, 5555);
        assert_eq!(ep.connect_target(), "127.0.0.1:5555");
        assert_eq!(ep.connect_command(), "adb connect 127.0.0.1:5555");
    }

    #[test]
    fn derives_second_instance_endpoint() {
        let ep = AdbEndpoint::from_serial("emulator-5556").expect("endpoint");
        assert_eq!(ep.port, 5557);
    }

    #[test]
    fn rejects_serials_without_a_tcp_endpoint() {
        assert!(AdbEndpoint::from_serial("R58M12345AB").is_none());
        assert!(AdbEndpoint::from_serial("emulator-abc").is_none());
        // u16 overflow guard: 65535 + 1 must not wrap to 0.
        assert!(AdbEndpoint::from_serial("emulator-65535").is_none());
    }

    #[test]
    fn root_status_disabled_is_not_available_and_fails_require_su() {
        let status = RootStatus::disabled();
        assert!(!status.su_available);
        assert!(!status.magisk_present);
        assert!(status.detail.is_some());
        let err = status.require_su().expect_err("must reject without su");
        assert!(matches!(err, KukuError::RootIncompatible(_)));
    }

    #[test]
    fn root_status_with_su_passes_require_su() {
        let status = RootStatus {
            root_enabled_in_config: true,
            su_available: true,
            magisk_present: true,
            detail: None,
        };
        assert!(status.require_su().is_ok());
    }

    #[test]
    fn runtime_heartbeat_staleness_and_enum_serialization() {
        let rt = VmRuntime {
            vm_id: VmId::from("vm-rt-1"),
            owner_pid: 4242,
            owner_kind: OwnerKind::Gui,
            serial: Some("emulator-5554".to_owned()),
            console_port: Some(5554),
            adb_port: Some(5555),
            grpc_port: Some(8556),
            qmp_socket: Some("/tmp/qmp.sock".to_owned()),
            iosurface_socket: Some("/tmp/iosurface.sock".to_owned()),
            qemu_pid: Some(4300),
            started_at_ms: 1_000,
            heartbeat_ms: 5_000,
            display: DisplayMode::Windowed,
            window_hidden: false,
            root_mode: RootMode::SuOnly,
            capabilities: None,
            capabilities_cached_at_ms: None,
        };
        assert!(!rt.is_heartbeat_stale(15_000));
        assert!(rt.is_heartbeat_stale(15_001));
        assert!(!rt.is_heartbeat_stale(4_000));

        assert_eq!(OwnerKind::Gui.as_str(), "gui");
        assert_eq!(OwnerKind::Headless.as_str(), "headless");
        assert_eq!(OwnerKind::Cli.as_str(), "cli");
        assert_eq!(WindowMode::default().as_str(), "auto");
        assert_eq!(RootMode::default().as_str(), "su_only");
        assert_eq!(RootMode::AdbdRoot.as_str(), "adbd_root");
        assert_eq!(DisplayMode::default().as_str(), "windowed");

        let report = DoctorReport {
            vm_id: Some(VmId::from("vm-rt-1")),
            ok: false,
            checks: vec![DoctorCheck {
                id: "frida_inject".to_owned(),
                ok: false,
                source: Some("config".to_owned()),
                mode: None,
                policy: None,
                reason: Some("api36_ptrace_denied".to_owned()),
                hint: Some("Use API 35 for Frida process enumeration".to_owned()),
            }],
        };
        let json = serde_json::to_value(&report).expect("serialize doctor report");
        assert!(json["checks"][0].get("mode").is_none());
        assert_eq!(json["checks"][0]["source"], "config");
        assert_eq!(json["checks"][0]["reason"], "api36_ptrace_denied");
    }

    #[test]
    fn error_codes_cover_all_domain_variants() {
        let cases: Vec<(KukuError, &str)> = vec![
            (KukuError::InvalidConfig("x".into()), "invalid_config"),
            (KukuError::VmNotFound("x".into()), "vm_not_found"),
            (KukuError::VmAlreadyExists("x".into()), "vm_already_exists"),
            (
                KukuError::InvalidState {
                    id: "x".into(),
                    action: "stop",
                    state: "stopped".into(),
                },
                "invalid_state",
            ),
            (KukuError::AdmissionDenied("x".into()), "admission_denied"),
            (KukuError::RootIncompatible("x".into()), "root_incompatible"),
            (KukuError::Backend("x".into()), "backend_error"),
            (KukuError::Qmp("x".into()), "qmp_error"),
            (KukuError::ImageProvision("x".into()), "image_provision_error"),
            (KukuError::Graphics("x".into()), "graphics_error"),
            (KukuError::Automation("x".into()), "automation_error"),
            (KukuError::Location("x".into()), "location_error"),
            (KukuError::Recording("x".into()), "recording_error"),
            (KukuError::FileShare("x".into()), "file_share_error"),
            (
                KukuError::Io(std::io::Error::other("io")),
                "io_error",
            ),
            (
                KukuError::OwnerConflict {
                    holder_pid: 100,
                    holder_kind: OwnerKind::Headless,
                },
                "owner_conflict",
            ),
            (
                KukuError::WindowUnavailable {
                    reason: "headless".into(),
                    hint: "enable owner_autostart_gui".into(),
                },
                "window_unavailable",
            ),
            (
                KukuError::AdbRootUnavailable {
                    reason: AdbRootFailure::PlayIntegrityBlocked,
                },
                "adb_root_unavailable",
            ),
            (
                KukuError::InjectionUnavailable {
                    api: 36,
                    reason: "ptrace restricted".into(),
                },
                "injection_unavailable",
            ),
            (
                KukuError::PortLeaseConflict {
                    console_port: 5554,
                    holder_pid: 200,
                },
                "port_lease_conflict",
            ),
            (
                KukuError::StableSerialConflict {
                    requested: 5554,
                    holder_vm: "vm-a".into(),
                },
                "stable_serial_conflict",
            ),
        ];
        for (err, code) in cases {
            assert_eq!(err.error_code(), code);
            assert!(!err.to_string().is_empty());
        }
        assert!(AdbRootFailure::NotDebuggable.to_string().contains("adbd"));
        assert!(AdbRootFailure::RootDisabledInConfig.to_string().contains("root_enabled"));
        assert!(AdbRootFailure::TransportError("eof".into()).to_string().contains("eof"));
    }
}
