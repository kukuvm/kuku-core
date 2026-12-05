use thiserror::Error;

use crate::integration::{AdbRootFailure, OwnerKind};

/// Unified domain error type for KuKuVM core operations across L1–L5 and ADR-1..ADR-7 (`docs/17`).
#[derive(Debug, Error)]
pub enum KukuError {
    #[error("Invalid VM configuration: {0}")]
    InvalidConfig(String),

    #[error("VM not found: {0}")]
    VmNotFound(String),

    #[error("VM already exists: {0}")]
    VmAlreadyExists(String),

    #[error("Invalid VM state transition for '{id}': cannot {action} while in {state} state")]
    InvalidState {
        id: String,
        action: &'static str,
        state: String,
    },

    #[error("Hypervisor admission denied: {0}")]
    AdmissionDenied(String),

    #[error("Root compatibility check failed: {0}")]
    RootIncompatible(String),

    #[error("QEMU backend error: {0}")]
    Backend(String),

    #[error("QMP protocol error: {0}")]
    Qmp(String),

    #[error("Image provisioning error: {0}")]
    ImageProvision(String),

    #[error("Graphics environment error: {0}")]
    Graphics(String),

    #[error("Automation / playback error: {0}")]
    Automation(String),

    #[error("Virtual location error: {0}")]
    Location(String),

    #[error("Screen recording error: {0}")]
    Recording(String),

    #[error("File share error: {0}")]
    FileShare(String),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Workspace owner lock held by {holder_kind} process (PID {holder_pid})")]
    OwnerConflict {
        holder_pid: u32,
        holder_kind: OwnerKind,
    },

    #[error("VM window unavailable: {reason} ({hint})")]
    WindowUnavailable {
        reason: String,
        hint: String,
    },

    #[error("adb root unavailable: {reason}")]
    AdbRootUnavailable {
        reason: AdbRootFailure,
    },

    #[error("Dynamic injection unavailable on Android API {api}: {reason}")]
    InjectionUnavailable {
        api: u32,
        reason: String,
    },

    #[error("Emulator console port {console_port} is leased by active process PID {holder_pid}")]
    PortLeaseConflict {
        console_port: u16,
        holder_pid: u32,
    },

    #[error("Stable console port {requested} is already bound to VM '{holder_vm}'")]
    StableSerialConflict {
        requested: u16,
        holder_vm: String,
    },
}

impl KukuError {
    /// Machine-readable snake_case error code for MCP and CLI compatibility layers (`docs/17` §6.3).
    pub fn error_code(&self) -> &'static str {
        match self {
            Self::InvalidConfig(_) => "invalid_config",
            Self::VmNotFound(_) => "vm_not_found",
            Self::VmAlreadyExists(_) => "vm_already_exists",
            Self::InvalidState { .. } => "invalid_state",
            Self::AdmissionDenied(_) => "admission_denied",
            Self::RootIncompatible(_) => "root_incompatible",
            Self::Backend(_) => "backend_error",
            Self::Qmp(_) => "qmp_error",
            Self::ImageProvision(_) => "image_provision_error",
            Self::Graphics(_) => "graphics_error",
            Self::Automation(_) => "automation_error",
            Self::Location(_) => "location_error",
            Self::Recording(_) => "recording_error",
            Self::FileShare(_) => "file_share_error",
            Self::Io(_) => "io_error",
            Self::OwnerConflict { .. } => "owner_conflict",
            Self::WindowUnavailable { .. } => "window_unavailable",
            Self::AdbRootUnavailable { .. } => "adb_root_unavailable",
            Self::InjectionUnavailable { .. } => "injection_unavailable",
            Self::PortLeaseConflict { .. } => "port_lease_conflict",
            Self::StableSerialConflict { .. } => "stable_serial_conflict",
        }
    }
}

pub type Result<T> = std::result::Result<T, KukuError>;
