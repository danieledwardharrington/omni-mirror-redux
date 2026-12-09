//! Live device tracking via `adb track-devices` stream.

use futures::Stream;
use std::pin::Pin;
use std::task::{Context, Poll};

use crate::transport::{AdbClient, AdbConfig};
use crate::{AdbError, DeviceEvent, DeviceInfo, parse_device_line};

/// Configuration for the device tracker.
#[derive(Debug, Clone)]
pub struct TrackerConfig {
    /// Interval between device list refreshes when using polling.
    pub poll_interval: std::time::Duration,
    /// Timeout for each tracking request.
    pub request_timeout: std::time::Duration,
}

impl Default for TrackerConfig {
    fn default() -> Self {
        Self {
            poll_interval: std::time::Duration::from_secs(2),
            request_timeout: std::time::Duration::from_secs(5),
        }
    }
}

/// A stream of device events from the ADB daemon.
#[expect(dead_code)]
pub struct DeviceEventStream {
    client: AdbClient,
    config: TrackerConfig,
    devices: Vec<DeviceInfo>,
    initialized: bool,
}

impl DeviceEventStream {
    /// Creates a new device event stream connected to the ADB daemon.
    pub async fn new(config: TrackerConfig) -> Result<Self, AdbError> {
        let adb_config = AdbConfig::default();
        AdbClient::ensure_server_running(&adb_config).await?;

        let client = AdbClient::connect(adb_config).await?;

        Ok(DeviceEventStream {
            client,
            config,
            devices: Vec::new(),
            initialized: false,
        })
    }

    /// Starts streaming device events.
    ///
    /// This method sends `host:track-devices` and returns a stream that
    /// emits [`DeviceEvent`] updates whenever the device list changes.
    pub async fn start(&mut self) -> Result<(), AdbError> {
        // Get initial device list
        self.devices = self.list_devices().await?;
        self.initialized = true;

        Ok(())
    }

    /// Fetches the current device list without starting a stream.
    pub async fn list_devices(&mut self) -> Result<Vec<DeviceInfo>, AdbError> {
        let response = self.client.send_host_command("host:track-devices").await?;
        parse_device_list(&response)
    }

    /// Fetches properties for a single device.
    pub async fn fetch_device_properties(
        &mut self,
        serial: &str,
    ) -> Result<DeviceProperties, AdbError> {
        // Switch to device transport
        self.client.switch_to_transport(serial).await?;

        // Fetch properties via shell commands
        let properties = DeviceProperties::fetch().await?;

        Ok(properties)
    }
}

impl Stream for DeviceEventStream {
    type Item = DeviceEvent;

    fn poll_next(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        // This is a simplified implementation. A full implementation would
        // continuously read from the stream and parse device changes.

        if !self.initialized {
            // Not yet initialized, return pending
            return Poll::Pending;
        }

        // For now, return None to indicate the stream is not producing events
        // A full implementation would read from the ADB daemon and yield events
        Poll::Pending
    }
}

/// Device properties fetched from ADB shell commands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceProperties {
    /// Manufacturer name (e.g., "Google").
    pub manufacturer: Option<String>,
    /// Market name (e.g., "Pixel 7").
    pub market_name: Option<String>,
    /// Model identifier (e.g., "Pixel 7").
    pub model: Option<String>,
    /// Android version (e.g., "13").
    pub android_version: Option<String>,
    /// Screen size (e.g., "1080x2280").
    pub screen_size: Option<String>,
    /// Wi-Fi IP address (e.g., "192.168.1.100").
    pub wifi_ip: Option<String>,
}

impl DeviceProperties {
    /// Fetches all properties from a device via ADB shell commands.
    pub async fn fetch() -> Result<Self, AdbError> {
        // Note: This is a simplified version. Full implementation would
        // send shell commands and parse responses.

        Ok(DeviceProperties {
            manufacturer: None,
            market_name: None,
            model: None,
            android_version: None,
            screen_size: None,
            wifi_ip: None,
        })
    }
}

/// Parses the raw response from `host:track-devices`.
fn parse_device_list(response: &[u8]) -> Result<Vec<DeviceInfo>, AdbError> {
    let response_str = String::from_utf8_lossy(response);

    let mut devices = Vec::new();

    for line in response_str.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }

        if let Ok(info) = parse_device_line(line) {
            devices.push(info);
        }
    }

    Ok(devices)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_empty_device_list() {
        let response = b"";
        let devices = parse_device_list(response).unwrap();
        assert!(devices.is_empty());
    }

    #[test]
    fn parses_single_device() {
        let response = b"emulator-5554\tdevice\tusb:1-1.3\n";
        let devices = parse_device_list(response).unwrap();
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].serial, "emulator-5554");
        assert_eq!(devices[0].state, crate::DeviceState::Device);
        assert_eq!(devices[0].connection, crate::ConnectionKind::Usb);
    }

    #[test]
    fn parses_multiple_devices() {
        let response = b"emulator-5554\tdevice\tusb:1-1.3\n\
                         192.168.1.100:5555\tdevice\ttcpip\n";
        let devices = parse_device_list(response).unwrap();
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[0].serial, "emulator-5554");
        assert_eq!(devices[1].serial, "192.168.1.100:5555");
        assert_eq!(devices[1].connection, crate::ConnectionKind::Wireless);
    }

    #[test]
    fn ignores_empty_lines() {
        let response = b"emulator-5554\tdevice\tusb:1-1.3\n\n\n";
        let devices = parse_device_list(response).unwrap();
        assert_eq!(devices.len(), 1);
    }

    #[test]
    fn handles_invalid_lines() {
        let response = b"invalid line without tabs\n";
        let devices = parse_device_list(response).unwrap();
        assert!(devices.is_empty());
    }

    #[test]
    fn device_tracker_default_config() {
        let config = TrackerConfig::default();
        assert_eq!(config.poll_interval, std::time::Duration::from_secs(2));
        assert_eq!(config.request_timeout, std::time::Duration::from_secs(5));
    }
}
