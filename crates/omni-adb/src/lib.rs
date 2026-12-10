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

    /// Failed to parse device information from ADB output.
    #[error("failed to parse device info: {0}")]
    ParseDevice(String),
}

/// Device state reported by `adb track-devices`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceState {
    /// Device is connected and accepting ADB commands.
    Device,
    /// Device is connected but not authorized for ADB.
    Unauthorized,
    /// Device is connected but not responding.
    Offline,
    /// Device is in recovery mode.
    Recovery,
    /// Device state is unknown.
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
    /// Device is connected via USB.
    Usb,
    /// Device is connected wirelessly.
    Wireless,
}

impl ConnectionKind {
    /// Infers connection type from serial number patterns.
    pub fn from_serial(serial: &str) -> Self {
        // Wireless connections use IP:port format
        if serial.contains(':') {
            return ConnectionKind::Wireless;
        }

        // Emulators have specific serial patterns
        if serial.starts_with("emulator-") {
            return ConnectionKind::Usb;
        }

        // Default to USB for other serials
        ConnectionKind::Usb
    }
}

/// High-level metadata describing a tracked Android device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    /// Unique ADB serial number.
    pub serial: String,
    /// User-friendly display name (manufacturer + model).
    pub display_name: String,
    /// Current connection state.
    pub state: DeviceState,
    /// Physical transport type.
    pub connection: ConnectionKind,
}

/// Event emitted by the device tracker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceEvent {
    /// Device list has been updated.
    Updated(Vec<DeviceInfo>),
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

/// Parses a single line from `adb track-devices` output into [`DeviceInfo`].
///
/// Expected format: `<serial>\t<state>\t<transport>\n`
pub fn parse_device_line(line: &str) -> Result<DeviceInfo, AdbError> {
    let parts: Vec<&str> = line.split('\t').collect();
    if parts.len() < 2 {
        return Err(AdbError::ParseDevice(format!(
            "expected at least 2 tab-separated fields, got {}",
            parts.len()
        )));
    }

    let serial = parts[0].trim().to_string();
    let state = DeviceState::from_token(parts[1]);
    let connection = if parts.len() > 2 {
        parse_connection_kind(parts[2])
    } else {
        ConnectionKind::from_serial(&serial)
    };

    // Build display name: prefer manufacturer + model from serial hints
    let display_name = build_display_name(&serial, &connection);

    Ok(DeviceInfo {
        serial,
        display_name,
        state,
        connection,
    })
}

/// Builds a human-readable display name from device info.
fn build_display_name(serial: &str, connection: &ConnectionKind) -> String {
    // Try to extract model from serial hints
    let model_hint = extract_model_from_serial(serial);

    match (connection, model_hint) {
        (ConnectionKind::Wireless, Some(model)) => format!("{} (WiFi)", model),
        (ConnectionKind::Wireless, None) => format!("{} (WiFi)", serial),
        (ConnectionKind::Usb, Some(model)) => model,
        (ConnectionKind::Usb, None) => format!("{} (USB)", serial),
    }
}

/// Extracts model name from serial if present.
fn extract_model_from_serial(serial: &str) -> Option<String> {
    // Emulator serials: emulator-5554
    if serial.starts_with("emulator-") {
        return Some("Android Emulator".to_string());
    }

    // Physical device serials often contain model info
    // This is a simple heuristic; real implementation would use ADB property queries
    None
}

/// Parses connection kind from transport descriptor.
fn parse_connection_kind(transport: &str) -> ConnectionKind {
    // USB transport descriptors often contain "usb:" prefix
    if transport.starts_with("usb:") {
        return ConnectionKind::Usb;
    }

    // Wireless connections use "tcpip" or IP:port patterns
    if transport == "tcpip"
        || transport.contains(':')
        || transport.starts_with("192.168")
        || transport.starts_with("10.")
    {
        return ConnectionKind::Wireless;
    }

    // Default to USB for unknown transport types
    ConnectionKind::Usb
}

pub mod commands;
pub mod tracker;
pub mod transport;
pub mod wireless;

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

    #[test]
    fn parses_device_info_line() {
        let line = "emulator-5554\tdevice\tusb:1-1.3";
        let info = parse_device_line(line).unwrap();
        assert_eq!(info.serial, "emulator-5554");
        assert_eq!(info.state, DeviceState::Device);
        assert_eq!(info.connection, ConnectionKind::Usb);
    }

    #[test]
    fn infer_connection_kind_usb() {
        assert_eq!(
            ConnectionKind::from_serial("192.168.1.100:5555"),
            ConnectionKind::Wireless
        );
        assert_eq!(
            ConnectionKind::from_serial("emulator-5554"),
            ConnectionKind::Usb
        );
        assert_eq!(
            ConnectionKind::from_serial("0123456789ABCDEF"),
            ConnectionKind::Usb
        );
    }
}
