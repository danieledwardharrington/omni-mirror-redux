//! Asynchronous ADB protocol client and managed daemon fallback for Omni Mirror.

use thiserror::Error;

/// Errors produced by ADB transport, device tracking, or sync file operations.
#[derive(Debug, Error)]
pub enum AdbError {
    /// Connection to the local ADB daemon failed.
    #[error("ADB daemon connection failed: {0}")]
    DaemonUnavailable(String),

    /// Protocol framing or status reply from ADB was invalid.
    #[error("invalid ADB protocol response: {0}")]
    Protocol(String),

    /// ADB server returned an explicit `FAIL` status payload.
    #[error("ADB command failed: {0}")]
    CommandFailed(String),

    /// Underlying socket or process I/O failure.
    #[error("ADB I/O error: {0}")]
    Io(#[from] std::io::Error),
}

pub mod transport;

pub mod transport;

/// Connection state reported by `adb track-devices`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceState {
    Device,
    Unauthorized,
    Offline,
    Recovery,
    Unknown,
}

impl DeviceState {
    /// Parses a raw ADB status token into a typed [`DeviceState`].
    pub fn from_token(token: &str) -> Self {
        match token.trim() {
            "device" => Self::Device,
            "unauthorized" => Self::Unauthorized,
            "offline" => Self::Offline,
            "recovery" => Self::Recovery,
            _ => Self::Unknown,
        }
    }
}

/// Physical transport kind inferred from an ADB serial identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionKind {
    Usb,
    Wireless,
}

/// High-level metadata describing a tracked Android device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    pub serial: String,
    pub display_name: String,
    pub state: DeviceState,
    pub connection: ConnectionKind,
}

/// Encodes an ADB smart-socket request with its 4-character hex length prefix.
pub fn encode_smart_socket_frame(payload: &str) -> Result<Vec<u8>, AdbError> {
    if payload.len() > 0xffff {
        return Err(AdbError::Protocol(format!(
            "smart-socket payload exceeds 65535 bytes ({})",
            payload.len()
        )));
    }
    let header = format!("{:04x}", payload.len());
    let mut out = Vec::with_capacity(4 + payload.len());
    out.extend_from_slice(header.as_bytes());
    out.extend_from_slice(payload.as_bytes());
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_device_states_accurately() {
        assert_eq!(DeviceState::from_token("device"), DeviceState::Device);
        assert_eq!(
            DeviceState::from_token("unauthorized"),
            DeviceState::Unauthorized
        );
        assert_eq!(DeviceState::from_token("offline"), DeviceState::Offline);
        assert_eq!(DeviceState::from_token("sideload"), DeviceState::Unknown);
    }

    #[test]
    fn encodes_smart_socket_length_prefix() {
        let frame = encode_smart_socket_frame("host:version").unwrap();
        assert_eq!(frame, b"000chost:version");
    }
}
