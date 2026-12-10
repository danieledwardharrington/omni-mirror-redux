//! ADB smart-socket transport layer for communicating with the ADB daemon.

use crate::{AdbError, encode_smart_socket_frame};
use std::net::SocketAddr;

use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Configuration for ADB server connection.
#[derive(Debug, Clone)]
pub struct AdbConfig {
    /// The address of the ADB server.
    pub addr: SocketAddr,
}

#[allow(clippy::expect_used)]
impl Default for AdbConfig {
    fn default() -> Self {
        Self {
            addr: "127.0.0.1:5037"
                .parse()
                .expect("invalid default ADB address"),
        }
    }
}

/// An ADB smart-socket client connection.
pub struct AdbClient {
    stream: Option<tokio::net::TcpStream>,
}

impl AdbClient {
    /// Creates a new ADB client connected to the configured address.
    pub async fn connect(config: AdbConfig) -> Result<Self, AdbError> {
        let stream = tokio::net::TcpStream::connect(config.addr)
            .await
            .map_err(|e| {
                AdbError::DaemonUnavailable(format!(
                    "Failed to connect to ADB server at {}: {}",
                    config.addr, e
                ))
            })?;

        Ok(AdbClient {
            stream: Some(stream),
        })
    }

    /// Ensures the ADB server is running.
    ///
    /// This method probes the ADB server address. If connection fails with a
    /// ConnectionRefused error, it attempts to start the ADB server by running
    /// `adb start-server` and then retries the connection.
    pub async fn ensure_server_running(config: &AdbConfig) -> Result<(), AdbError> {
        // First try to connect to the ADB server
        match tokio::net::TcpStream::connect(config.addr).await {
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
        let output = tokio::process::Command::new(&adb_path)
            .arg("start-server")
            .output()
            .await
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
        let retry_duration = std::time::Duration::from_secs(5);
        let retry_interval = std::time::Duration::from_millis(100);
        let deadline = std::time::Instant::now() + retry_duration;

        loop {
            match tokio::net::TcpStream::connect(config.addr).await {
                Ok(_) => return Ok(()), // Connection successful
                Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
                    if std::time::Instant::now() >= deadline {
                        break;
                    }
                    tokio::time::sleep(retry_interval).await;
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
    pub async fn send_host_command(&mut self, command: &str) -> Result<Vec<u8>, AdbError> {
        let stream = self
            .stream
            .as_mut()
            .ok_or_else(|| AdbError::Protocol("Client not connected".to_string()))?;

        let frame = encode_smart_socket_frame(command)?;
        stream.write_all(&frame).await.map_err(AdbError::Io)?;

        // Read status (4 bytes)
        let mut status_bytes = [0u8; 4];
        stream
            .read_exact(&mut status_bytes)
            .await
            .map_err(|e| AdbError::Protocol(format!("Failed to read status: {}", e)))?;

        let status = std::str::from_utf8(&status_bytes)
            .map_err(|e| AdbError::Protocol(format!("Invalid status encoding: {}", e)))?;

        match status {
            "OKAY" => {
                // Read payload length (4 bytes in big-endian format)
                let mut length_bytes = [0u8; 4];
                stream.read_exact(&mut length_bytes).await.map_err(|e| {
                    AdbError::Protocol(format!("Failed to read payload length: {}", e))
                })?;

                let length = u32::from_be_bytes(length_bytes) as usize;

                // Read payload
                let mut payload = vec![0u8; length];
                if length > 0 {
                    stream.read_exact(&mut payload).await.map_err(|e| {
                        AdbError::Protocol(format!("Failed to read payload: {}", e))
                    })?;
                }

                Ok(payload)
            }
            "FAIL" => {
                // Read error message length (4 bytes in big-endian format)
                let mut length_bytes = [0u8; 4];
                stream.read_exact(&mut length_bytes).await.map_err(|e| {
                    AdbError::Protocol(format!("Failed to read error length: {}", e))
                })?;

                let length = u32::from_be_bytes(length_bytes) as usize;

                // Read error message
                let mut error_msg = vec![0u8; length];
                if length > 0 {
                    stream.read_exact(&mut error_msg).await.map_err(|e| {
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
    /// This method sends a `host:transport:<serial>` command and replaces the internal
    /// stream with a new connection for further ADB sub-protocols like `shell:`, `sync:`, or `reverse:`.
    pub async fn switch_to_transport(&mut self, serial: &str) -> Result<(), AdbError> {
        let command = format!("host:transport:{}", serial);
        self.send_host_command(&command).await?;

        // Create a new connection for the device transport
        let adb_config = AdbConfig::default();
        let new_stream = tokio::net::TcpStream::connect(adb_config.addr)
            .await
            .map_err(|e| {
                AdbError::DaemonUnavailable(format!(
                    "Failed to connect to ADB server for device transport: {}",
                    e
                ))
            })?;

        self.stream = Some(new_stream);
        Ok(())
    }

    /// Executes a shell command and returns stdout.
    pub async fn execute_stdout(&mut self, command: &str) -> Result<Vec<u8>, AdbError> {
        let full_command = format!("shell:{}", command);
        let response = self.send_host_command(&full_command).await?;

        // Parse shell response - first 4 bytes are exit code, rest is stdout
        if response.len() < 4 {
            return Err(AdbError::Protocol("Shell response too short".to_string()));
        }

        Ok(response[4..].to_vec())
    }

    /// Executes a shell command and returns the exit code.
    pub async fn execute_exit_code(&mut self, command: &str) -> Result<i32, AdbError> {
        let full_command = format!("shell:{}", command);
        let response = self.send_host_command(&full_command).await?;

        if response.len() < 4 {
            return Err(AdbError::Protocol("Shell response too short".to_string()));
        }

        Ok(i32::from_be_bytes([
            response[0],
            response[1],
            response[2],
            response[3],
        ]))
    }
}
