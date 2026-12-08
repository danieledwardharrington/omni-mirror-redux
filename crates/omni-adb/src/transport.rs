//! ADB smart-socket transport layer for communicating with the ADB daemon.

use crate::{AdbError, encode_smart_socket_frame};
use std::io::{Read, Write};
use std::net::SocketAddr;
use std::process::Command;
use std::time::{Duration, Instant};

/// Configuration for ADB server connection.
#[derive(Debug, Clone)]
pub struct AdbConfig {
    /// The address of the ADB server.
    pub addr: SocketAddr,
}

impl Default for AdbConfig {
    fn default() -> Self {
        Self {
            addr: "127.0.0.1:5037".parse().unwrap(),
        }
    }
}

/// An ADB smart-socket client connection.
pub struct AdbClient {
    stream: std::net::TcpStream,
}

impl AdbClient {
    /// Creates a new ADB client connected to the configured address.
    pub fn connect(config: AdbConfig) -> Result<Self, AdbError> {
        let stream = std::net::TcpStream::connect(config.addr).map_err(|e| {
            AdbError::DaemonUnavailable(format!(
                "Failed to connect to ADB server at {}: {}",
                config.addr, e
            ))
        })?;

        Ok(AdbClient { stream })
    }

    /// Ensures the ADB server is running.
    ///
    /// This method probes the ADB server address. If connection fails with a
    /// ConnectionRefused error, it attempts to start the ADB server by running
    /// `adb start-server` and then retries the connection.
    pub fn ensure_server_running(config: &AdbConfig) -> Result<(), AdbError> {
        // First try to connect to the ADB server
        match std::net::TcpStream::connect(config.addr) {
            Ok(_) => return Ok(()), // Connection successful
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
                // Connection refused, attempt to start the server
            }
            Err(e) => {
                return Err(AdbError::DaemonUnavailable(format!(
                    "Failed to connect to ADB server at {}: {}",
                    config.addr, e
                )));
            }
        }

        // Locate adb executable and start the server
        let adb_path = Self::find_adb_executable()?;
        let output = Command::new(&adb_path)
            .arg("start-server")
            .output()
            .map_err(|e| {
                AdbError::DaemonUnavailable(format!("Failed to start ADB server: {}", e))
            })?;

        if !output.status.success() {
            return Err(AdbError::DaemonUnavailable(format!(
                "ADB server failed to start: {}",
                String::from_utf8_lossy(&output.stderr)
            )));
        }

        // Retry connection with a timeout
        let retry_duration = Duration::from_secs(5);
        let retry_interval = Duration::from_millis(100);
        let deadline = Instant::now() + retry_duration;

        loop {
            match std::net::TcpStream::connect(config.addr) {
                Ok(_) => return Ok(()), // Connection successful
                Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
                    if Instant::now() >= deadline {
                        break;
                    }
                    std::thread::sleep(retry_interval);
                }
                Err(e) => {
                    return Err(AdbError::DaemonUnavailable(format!(
                        "Failed to connect to ADB server after starting daemon: {}",
                        e
                    )));
                }
            }
        }

        Err(AdbError::DaemonUnavailable(format!(
            "ADB server did not start within {} seconds at {}",
            retry_duration.as_secs(),
            config.addr
        )))
    }

    /// Finds the adb executable in the assets directory or PATH.
    fn find_adb_executable() -> Result<String, AdbError> {
        // First check if adb is available in PATH
        if let Ok(path) = which::which("adb") {
            return Ok(path.to_string_lossy().to_string());
        }

        // If not found in PATH, try to locate it in assets
        #[cfg(target_os = "windows")]
        let adb_filename = "adb.exe";

        #[cfg(not(target_os = "windows"))]
        let adb_filename = "adb";

        let asset_path = format!(
            "assets/platform-tools/{}/{}",
            std::env::consts::OS,
            adb_filename
        );

        if std::path::Path::new(&asset_path).exists() {
            return Ok(asset_path);
        }

        Err(AdbError::DaemonUnavailable(
            "Could not find adb executable in PATH or assets directory".to_string(),
        ))
    }

    /// Sends a host command and reads the response.
    pub fn send_host_command(&mut self, command: &str) -> Result<Vec<u8>, AdbError> {
        let frame = encode_smart_socket_frame(command)?;
        self.stream.write_all(&frame).map_err(AdbError::Io)?;

        // Read status (4 bytes)
        let mut status_bytes = [0u8; 4];
        self.stream
            .read_exact(&mut status_bytes)
            .map_err(|e| AdbError::Protocol(format!("Failed to read status: {}", e)))?;

        let status = std::str::from_utf8(&status_bytes)
            .map_err(|e| AdbError::Protocol(format!("Invalid status encoding: {}", e)))?;

        match status {
            "OKAY" => {
                // Read payload length (4 bytes in big-endian format)
                let mut length_bytes = [0u8; 4];
                self.stream.read_exact(&mut length_bytes).map_err(|e| {
                    AdbError::Protocol(format!("Failed to read payload length: {}", e))
                })?;

                let length = u32::from_be_bytes(length_bytes) as usize;

                // Read payload
                let mut payload = vec![0u8; length];
                if length > 0 {
                    self.stream.read_exact(&mut payload).map_err(|e| {
                        AdbError::Protocol(format!("Failed to read payload: {}", e))
                    })?;
                }

                Ok(payload)
            }
            "FAIL" => {
                // Read error message length (4 bytes in big-endian format)
                let mut length_bytes = [0u8; 4];
                self.stream.read_exact(&mut length_bytes).map_err(|e| {
                    AdbError::Protocol(format!("Failed to read error length: {}", e))
                })?;

                let length = u32::from_be_bytes(length_bytes) as usize;

                // Read error message
                let mut error_msg = vec![0u8; length];
                if length > 0 {
                    self.stream.read_exact(&mut error_msg).map_err(|e| {
                        AdbError::Protocol(format!("Failed to read error message: {}", e))
                    })?;
                }

                let error_str = String::from_utf8(error_msg).map_err(|e| {
                    AdbError::Protocol(format!("Invalid error message encoding: {}", e))
                })?;

                Err(AdbError::CommandFailed(error_str))
            }
            _ => Err(AdbError::Protocol(format!("Unexpected status: {}", status))),
        }
    }

    /// Switches the connection to a device transport.
    ///
    /// This method sends a `host:transport:<serial>` command and returns the
    /// underlying TcpStream ready for further ADB sub-protocols like `shell:`, `sync:`, or `reverse:`.
    pub fn switch_to_transport(&mut self, serial: &str) -> Result<std::net::TcpStream, AdbError> {
        let command = format!("host:transport:{}", serial);
        self.send_host_command(&command)?;

        // Return the stream for further use (cloning the stream)
        Ok(self.stream.try_clone().map_err(AdbError::Io)?)
    }
}
