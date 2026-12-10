//! Wireless ADB and mDNS discovery for device pairing and connection.
//!
//! This module provides support for:
//! - Legacy wireless ADB via `tcpip 5555` and `host:connect`
//! - Android 11+ pairing protocol with `adb pair <ip:port> <code>`
//! - mDNS discovery for `_adb-tls-connect._tcp.local.` and `_adb-tls-pairing._tcp.local.`

use crate::AdbError;
use std::net::{IpAddr, Ipv4Addr};

/// Maximum retry attempts for wireless operations.
const MAX_RETRY_ATTEMPTS: u32 = 3;

/// Retry delay in milliseconds between attempts.
const RETRY_DELAY_MS: u64 = 500;

/// Pairing code format for Android ADB pairing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingCode {
    /// The IP address and port of the device (e.g., "192.168.1.100:5555").
    pub address: String,
    /// The pairing code displayed on the device (8-digit numeric string).
    pub code: String,
}

impl PairingCode {
    /// Creates a new pairing code entry.
    pub fn new(address: impl Into<String>, code: impl Into<String>) -> Self {
        Self {
            address: address.into(),
            code: code.into(),
        }
    }

    /// Parses a pairing code from a string in the format "ip:port code".
    pub fn from_string(s: &str) -> Result<Self, AdbError> {
        let parts: Vec<&str> = s.split_whitespace().collect();
        if parts.len() != 2 {
            return Err(AdbError::Protocol(format!(
                "expected format 'ip:port code', got '{}'",
                s
            )));
        }

        let address = parts[0].to_string();
        let code = parts[1].to_string();

        // Validate code is 8 digits
        if code.len() != 8 || !code.chars().all(|c| c.is_ascii_digit()) {
            return Err(AdbError::Protocol(format!(
                "pairing code must be 8 digits, got '{}'",
                code
            )));
        }

        Ok(PairingCode::new(address, code))
    }
}

/// Wireless connection state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WirelessState {
    /// Device is not connected wirelessly.
    Disconnected,
    /// Device is connected via legacy TCP/IP mode.
    TcpIp(u16),
    /// Device is connected via Android 11+ pairing with TLS.
    Paired,
}

/// Wireless ADB operations for pairing and connection management.
#[expect(dead_code)]
pub struct WirelessManager {
    client: crate::transport::AdbClient,
    serial: String,
}

impl WirelessManager {
    /// Creates a new wireless manager for a specific device.
    pub fn new(client: crate::transport::AdbClient, serial: impl Into<String>) -> Self {
        Self {
            client,
            serial: serial.into(),
        }
    }

    /// Switches a USB device to wireless TCP/IP mode.
    ///
    /// This enables the device to accept wireless connections on the specified port.
    ///
    /// # Arguments
    /// * `port` - The TCP port to use for wireless connections (default: 5555)
    ///
    /// # Returns
    /// The IP address of the device on the network.
    pub async fn tcpip(&mut self, port: u16) -> Result<IpAddr, AdbError> {
        let command = format!("tcpip:{}", port);
        let response = self.client.send_host_command(&command).await?;

        // The response contains the IP address as a string
        parse_ip_address(&response)
    }

    /// Connects to a wireless device at the given address.
    ///
    /// # Arguments
    /// * `address` - The device address in the format "ip:port"
    ///
    /// # Returns
    /// `Ok(())` if the connection was successful
    pub async fn connect(&mut self, address: impl Into<String>) -> Result<(), AdbError> {
        let address = address.into();
        let command = format!("host:connect:{}", address);

        // Retry on connection failures
        for attempt in 1..=MAX_RETRY_ATTEMPTS {
            match self.client.send_host_command(&command).await {
                Ok(response) => {
                    if parse_connect_status(&response) {
                        return Ok(());
                    }
                    return Err(AdbError::CommandFailed(format!(
                        "connection failed: {}",
                        String::from_utf8_lossy(&response)
                    )));
                }
                Err(_e) if attempt < MAX_RETRY_ATTEMPTS => {
                    tokio::time::sleep(std::time::Duration::from_millis(RETRY_DELAY_MS)).await;
                    continue;
                }
                Err(e) => return Err(e),
            }
        }

        Err(AdbError::CommandFailed(
            "connection attempt limit exceeded".to_string(),
        ))
    }

    /// Disconnects from a wireless device.
    ///
    /// # Arguments
    /// * `address` - The device address in the format "ip:port"
    pub async fn disconnect(&mut self, address: impl Into<String>) -> Result<(), AdbError> {
        let address = address.into();
        let command = format!("host:disconnect:{}", address);
        self.client.send_host_command(&command).await?;

        Ok(())
    }

    /// Lists all currently connected wireless devices.
    pub async fn list(&mut self) -> Result<Vec<String>, AdbError> {
        let command = "host:connect-list";
        let response = self.client.send_host_command(command).await?;

        parse_connect_list(&response)
    }

    /// Checks if a wireless device is connected.
    ///
    /// # Arguments
    /// * `address` - The device address to check
    pub async fn is_connected(&mut self, address: impl Into<String>) -> Result<bool, AdbError> {
        let address = address.into();
        let devices = self.list().await?;

        Ok(devices.iter().any(|d| d == &address))
    }

    /// Queries device properties via shell commands for wireless setup.
    pub async fn query_device_properties(&mut self) -> Result<DeviceProperties, AdbError> {
        // Get Wi-Fi IP address
        let ip_cmd = "ip -4 addr show | grep -oP '(?<=inet\\s)\\d+(\\.\\d+){3}' | head -n 1";
        let ip_output = self.client.execute_stdout(ip_cmd).await?;
        let wifi_ip = String::from_utf8_lossy(&ip_output).trim().to_string();

        // Get Wi-Fi SSID
        let ssid_cmd = "dumpsys wifi | grep -oP '(?<=SSID=)[^,]+' | head -n 1";
        let ssid_output = self.client.execute_stdout(ssid_cmd).await?;
        let wifi_ssid = String::from_utf8_lossy(&ssid_output).trim().to_string();

        Ok(DeviceProperties {
            wifi_ip,
            wifi_ssid,
            device_name: String::new(),
        })
    }
}

/// Device properties useful for wireless connection setup.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeviceProperties {
    /// The device's Wi-Fi IP address.
    pub wifi_ip: String,
    /// The Wi-Fi network SSID.
    pub wifi_ssid: String,
    /// The device's name/model.
    pub device_name: String,
}

/// Parses an IP address from a response.
fn parse_ip_address(response: &[u8]) -> Result<IpAddr, AdbError> {
    let response_str = String::from_utf8_lossy(response);
    let ip_str = response_str.trim();

    // Try to parse as IPv4 first
    if let Ok(ip) = ip_str.parse::<Ipv4Addr>() {
        return Ok(IpAddr::V4(ip));
    }

    // Try IPv6
    if let Ok(ip) = ip_str.parse::<std::net::IpAddr>() {
        return Ok(ip);
    }

    Err(AdbError::Protocol(format!(
        "invalid IP address in response: '{}'",
        ip_str
    )))
}

/// Parses the status of a connect command.
fn parse_connect_status(response: &[u8]) -> bool {
    let response_str = String::from_utf8_lossy(response);

    // ADB returns "OK" for successful connections
    response_str.trim().starts_with("OK")
}

/// Parses the list of connected devices from host:connect-list.
fn parse_connect_list(response: &[u8]) -> Result<Vec<String>, AdbError> {
    let response_str = String::from_utf8_lossy(response);
    let mut devices = Vec::new();

    for line in response_str.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with("OK") {
            continue;
        }

        // Format: "ip:port (device_name)"
        if let Some(ip_part) = line.split_whitespace().next() {
            devices.push(ip_part.to_string());
        }
    }

    Ok(devices)
}

/// Legacy wireless connection manager for tcpip mode.
#[expect(dead_code)]
pub struct LegacyWirelessManager {
    config: crate::transport::AdbConfig,
}

impl LegacyWirelessManager {
    /// Creates a new legacy wireless manager.
    pub fn new(config: crate::transport::AdbConfig) -> Self {
        Self { config }
    }

    /// Configures a device to listen for wireless connections on the specified port.
    ///
    /// This is equivalent to `adb tcpip <port>`.
    pub async fn configure_tcpip(&mut self, port: u16) -> Result<IpAddr, AdbError> {
        let mut cmd = tokio::process::Command::new("adb");
        cmd.arg("tcpip").arg(port.to_string());

        let output = cmd
            .output()
            .await
            .map_err(|e| AdbError::Io(std::io::Error::other(format!("adb tcpip failed: {}", e))))?;

        if !output.status.success() {
            return Err(AdbError::CommandFailed(format!(
                "adb tcpip failed: {}",
                String::from_utf8_lossy(&output.stderr)
            )));
        }

        // Parse the IP address from the command output
        let output_str = String::from_utf8_lossy(&output.stdout);
        parse_ip_address(output_str.as_bytes())
    }

    /// Connects to a wireless device using the legacy connect command.
    ///
    /// This is equivalent to `adb connect <ip:port>`.
    pub async fn connect(&mut self, address: impl Into<String>) -> Result<(), AdbError> {
        let address = address.into();
        let mut cmd = tokio::process::Command::new("adb");
        cmd.arg("connect").arg(&address);

        let output = cmd.output().await.map_err(|e| {
            AdbError::Io(std::io::Error::other(format!("adb connect failed: {}", e)))
        })?;

        let output_str = String::from_utf8_lossy(&output.stdout);

        if output.status.success() {
            if output_str.trim().starts_with("connected") {
                return Ok(());
            }
            return Err(AdbError::CommandFailed(output_str.trim().to_string()));
        }

        Err(AdbError::CommandFailed(format!(
            "adb connect failed: {}",
            String::from_utf8_lossy(&output.stderr)
        )))
    }
}

/// mDNS service discovery for ADB TLS services.
#[cfg(feature = "mdns")]
pub mod mdns {
    use super::*;
    use futures::StreamExt;
    use mdns_sd::{Daemon, ServiceDaemon, ServiceEvent, ServiceInfo};

    /// mDNS discovery result for an ADB TLS service.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct MdnsDiscoveryResult {
        /// The hostname of the discovered device.
        pub hostname: String,
        /// The IP address of the device.
        pub ip: IpAddr,
        /// The port number for the ADB TLS service.
        pub port: u16,
        /// The full service name (e.g., "device-name._adb-tls-connect._tcp.local").
        pub service_name: String,
    }

    /// mDNS service discovery for ADB TLS services.
    pub struct MdnsDiscovery {
        daemon: Option<ServiceDaemon>,
    }

    impl MdnsDiscovery {
        /// Creates a new mDNS discovery instance.
        pub fn new() -> Result<Self, AdbError> {
            let daemon = ServiceDaemon::new()
                .map_err(|e| AdbError::Protocol(format!("Failed to create mDNS daemon: {}", e)))?;
            Ok(Self {
                daemon: Some(daemon),
            })
        }

        /// Discovers ADB TLS services on the network.
        ///
        /// # Arguments
        /// * `timeout` - The discovery timeout in seconds
        pub async fn discover(
            &mut self,
            timeout: u64,
        ) -> Result<Vec<MdnsDiscoveryResult>, AdbError> {
            let daemon = self
                .daemon
                .as_ref()
                .ok_or_else(|| AdbError::Protocol("Daemon not initialized".to_string()))?;

            let timeout_duration = std::time::Duration::from_secs(timeout);
            let mut results = Vec::new();

            daemon
                .start()
                .map_err(|e| AdbError::Protocol(format!("Failed to start daemon: {}", e)))?;

            let service_name = "_adb-tls-connect._tcp.local";
            daemon
                .browse(service_name)
                .map_err(|e| AdbError::Protocol(format!("Failed to browse service: {}", e)))?;

            let mut discovered = tokio::time::timeout(timeout_duration, async {
                let mut results = Vec::new();
                loop {
                    match daemon.next_event().await {
                        Some(ServiceEvent::ServiceFound(_service_type, full_name)) => {
                            if let Ok(Some(info)) =
                                daemon.get_service_info(full_name.as_str()).await
                            {
                                if let Some(ip) = info.ip_addrs().next() {
                                    results.push(MdnsDiscoveryResult {
                                        hostname: info.hostname().to_string(),
                                        ip: *ip,
                                        port: info.port(),
                                        service_name: full_name.to_string(),
                                    });
                                }
                            }
                        }
                        Some(ServiceEvent::ServiceRemoved(_service_type, full_name)) => {
                            // Remove from results
                            results.retain(|r| r.service_name != full_name);
                        }
                        Some(ServiceEvent::ServiceInfoUpdated(_service_type, full_name)) => {
                            if let Ok(Some(info)) =
                                daemon.get_service_info(full_name.as_str()).await
                            {
                                if let Some(ip) = info.ip_addrs().next() {
                                    results.push(MdnsDiscoveryResult {
                                        hostname: info.hostname().to_string(),
                                        ip: *ip,
                                        port: info.port(),
                                        service_name: full_name.to_string(),
                                    });
                                }
                            }
                        }
                        None => break,
                        _ => {}
                    }
                }
                results
            })
            .await;

            match discovered {
                Ok(results) => Ok(results),
                Err(_) => Err(AdbError::Protocol("Discovery timeout".to_string())),
            }
        }

        /// Discovers ADB pairing services on the network.
        pub async fn discover_pairing_services(
            &mut self,
            timeout: u64,
        ) -> Result<Vec<MdnsDiscoveryResult>, AdbError> {
            let daemon = self
                .daemon
                .as_ref()
                .ok_or_else(|| AdbError::Protocol("Daemon not initialized".to_string()))?;

            let timeout_duration = std::time::Duration::from_secs(timeout);

            daemon
                .start()
                .map_err(|e| AdbError::Protocol(format!("Failed to start daemon: {}", e)))?;

            let service_name = "_adb-tls-pairing._tcp.local";
            daemon
                .browse(service_name)
                .map_err(|e| AdbError::Protocol(format!("Failed to browse service: {}", e)))?;

            let mut discovered = tokio::time::timeout(timeout_duration, async {
                let mut results = Vec::new();
                loop {
                    match daemon.next_event().await {
                        Some(ServiceEvent::ServiceFound(_service_type, full_name)) => {
                            if let Ok(Some(info)) =
                                daemon.get_service_info(full_name.as_str()).await
                            {
                                if let Some(ip) = info.ip_addrs().next() {
                                    results.push(MdnsDiscoveryResult {
                                        hostname: info.hostname().to_string(),
                                        ip: *ip,
                                        port: info.port(),
                                        service_name: full_name.to_string(),
                                    });
                                }
                            }
                        }
                        Some(ServiceEvent::ServiceRemoved(_service_type, full_name)) => {
                            // Remove from results
                            results.retain(|r| r.service_name != full_name);
                        }
                        Some(ServiceEvent::ServiceInfoUpdated(_service_type, full_name)) => {
                            if let Ok(Some(info)) =
                                daemon.get_service_info(full_name.as_str()).await
                            {
                                if let Some(ip) = info.ip_addrs().next() {
                                    results.push(MdnsDiscoveryResult {
                                        hostname: info.hostname().to_string(),
                                        ip: *ip,
                                        port: info.port(),
                                        service_name: full_name.to_string(),
                                    });
                                }
                            }
                        }
                        None => break,
                        _ => {}
                    }
                }
                results
            })
            .await;

            match discovered {
                Ok(results) => Ok(results),
                Err(_) => Err(AdbError::Protocol("Discovery timeout".to_string())),
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn test_mdns_creation() {
            let result = MdnsDiscovery::new();
            assert!(result.is_ok());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pairing_code_from_string() {
        let result = PairingCode::from_string("192.168.1.100:5555 12345678");
        assert!(result.is_ok());
        let code = result.unwrap();
        assert_eq!(code.address, "192.168.1.100:5555");
        assert_eq!(code.code, "12345678");
    }

    #[test]
    fn test_pairing_code_invalid_format() {
        let result = PairingCode::from_string("invalid");
        assert!(result.is_err());
    }

    #[test]
    fn test_pairing_code_invalid_code_length() {
        let result = PairingCode::from_string("192.168.1.100:5555 1234567");
        assert!(result.is_err());
    }

    #[test]
    fn test_pairing_code_non_numeric_code() {
        let result = PairingCode::from_string("192.168.1.100:5555 abcdefgh");
        assert!(result.is_err());
    }

    #[test]
    fn test_parse_ip_address() {
        let result = parse_ip_address(b"192.168.1.100");
        assert!(result.is_ok());
        assert_eq!(result.unwrap(), IpAddr::V4(Ipv4Addr::new(192, 168, 1, 100)));
    }

    #[test]
    fn test_parse_ip_address_invalid() {
        let result = parse_ip_address(b"not-an-ip");
        assert!(result.is_err());
    }

    #[test]
    fn test_parse_connect_status() {
        assert!(parse_connect_status(b"OK"));
        assert!(parse_connect_status(b"OK connected to 192.168.1.100:5555"));
        assert!(!parse_connect_status(b"FAILED"));
        assert!(!parse_connect_status(b"error: cannot connect"));
    }

    #[test]
    fn test_parse_connect_list() {
        let result = parse_connect_list(b"192.168.1.100:5555\n192.168.1.101:5555");
        assert!(result.is_ok());
        let devices = result.unwrap();
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[0], "192.168.1.100:5555");
        assert_eq!(devices[1], "192.168.1.101:5555");
    }

    #[test]
    fn test_parse_connect_list_with_ok() {
        let result = parse_connect_list(b"OK connected to 192.168.1.100:5555\n192.168.1.101:5555");
        assert!(result.is_ok());
        let devices = result.unwrap();
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0], "192.168.1.101:5555");
    }
}
