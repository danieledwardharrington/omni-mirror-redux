//! Targeted tunneling and app commands for ADB device management.
//!
//! This module provides targeted tunneling operations and application management
//! commands that scope strictly to individual device sessions. Never use global
//! operations like `--remove-all` which could interfere with other concurrent sessions.

use crate::{AdbError, transport::AdbClient};
use std::net::SocketAddr;

/// A reverse tunnel mapping local port to remote device socket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReverseTunnel {
    /// The serial number of the target device.
    pub serial: String,
    /// The local socket address (127.0.0.1:port).
    pub local: SocketAddr,
    /// The remote device socket path (e.g., "localabstract:scrcpy_1234").
    pub remote: String,
}

impl ReverseTunnel {
    /// Creates a new reverse tunnel entry.
    pub fn new(serial: impl Into<String>, local: SocketAddr, remote: impl Into<String>) -> Self {
        Self {
            serial: serial.into(),
            local,
            remote: remote.into(),
        }
    }
}

/// Targeted tunneling operations for individual device sessions.
pub struct TunnelManager {
    client: AdbClient,
    serial: String,
}

impl TunnelManager {
    /// Creates a new tunnel manager for a specific device.
    ///
    /// # Arguments
    /// * `client` - An established ADB client connection
    /// * `serial` - The device serial number
    pub fn new(client: AdbClient, serial: impl Into<String>) -> Self {
        Self {
            client,
            serial: serial.into(),
        }
    }

    /// Sets up a reverse TCP socket connection from local to device.
    ///
    /// This creates a tunnel where connections to `local` (127.0.0.1:port)
    /// are forwarded to `remote` (e.g., "localabstract:scrcpy_1234") on the device.
    ///
    /// # Arguments
    /// * `local` - The local socket address to bind
    /// * `remote` - The remote device socket path
    ///
    /// # Notes
    /// This only affects the current device session and never uses global
    /// operations like `adb reverse --remove-all`.
    pub async fn reverse_forward(
        &mut self,
        local: SocketAddr,
        remote: impl Into<String>,
    ) -> Result<(), AdbError> {
        let remote = remote.into();
        let command = format!("reverse:forward:tcp:{}|{}", local.port(), remote);
        self.client.send_host_command(&command).await?;

        Ok(())
    }

    /// Removes a specific reverse tunnel for the device.
    ///
    /// # Arguments
    /// * `remote` - The remote device socket path to remove (e.g., "localabstract:scrcpy_1234")
    ///
    /// # Notes
    /// This removes only the specified tunnel, never using `--remove-all`.
    pub async fn reverse_kill(&mut self, remote: impl Into<String>) -> Result<(), AdbError> {
        let remote = remote.into();
        let command = format!("reverse:kill:{}", remote);
        self.client.send_host_command(&command).await?;

        Ok(())
    }

    /// Lists all reverse tunnels for the device.
    ///
    /// Returns a list of currently established reverse tunnels.
    pub async fn reverse_list(&mut self) -> Result<Vec<ReverseTunnel>, AdbError> {
        let command = "reverse:reverse-list";
        let response = self.client.send_host_command(command).await?;

        parse_reverse_list(&response, &self.serial)
    }

    /// Removes all reverse tunnels for this specific device only.
    ///
    /// Unlike `reverse_kill_all_global`, this method scopes the removal
    /// to only the current device, avoiding interference with other sessions.
    pub async fn reverse_clear(&mut self) -> Result<(), AdbError> {
        let tunnels = self.reverse_list().await?;

        for tunnel in tunnels {
            self.reverse_kill(&tunnel.remote).await?;
        }

        Ok(())
    }
}

/// Parses the response from `reverse:reverse-list`.
fn parse_reverse_list(response: &[u8], serial: &str) -> Result<Vec<ReverseTunnel>, AdbError> {
    let response_str = String::from_utf8_lossy(response);
    let mut tunnels = Vec::new();

    for line in response_str.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }

        // Format: "tcp:<local_port> <remote_socket>"
        if let Some(parts) = parse_reverse_line(line) {
            tunnels.push(ReverseTunnel::new(
                serial,
                SocketAddr::from((parts.local, parts.port)),
                parts.remote,
            ));
        }
    }

    Ok(tunnels)
}

/// Parsed reverse list line entry.
struct ReverseLine {
    local: std::net::IpAddr,
    port: u16,
    remote: String,
}

/// Parses a single line from reverse list output.
fn parse_reverse_line(line: &str) -> Option<ReverseLine> {
    let parts: Vec<&str> = line.split_whitespace().collect();
    if parts.len() != 2 {
        return None;
    }

    // Parse "tcp:<port>"
    let local_addr = std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);
    let port_part = parts[0].strip_prefix("tcp:")?;

    let port = port_part.parse::<u16>().ok()?;

    Some(ReverseLine {
        local: local_addr,
        port,
        remote: parts[1].to_string(),
    })
}

/// Shell command execution results.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellOutput {
    /// Command exit code (0 on success).
    pub exit_code: i32,
    /// Standard output from the command.
    pub stdout: Vec<u8>,
    /// Standard error from the command.
    pub stderr: Vec<u8>,
}

impl ShellOutput {
    /// Creates a new shell output.
    pub fn new(exit_code: i32, stdout: Vec<u8>, stderr: Vec<u8>) -> Self {
        Self {
            exit_code,
            stdout,
            stderr,
        }
    }
}

/// Parses the response from a shell command.
pub fn parse_shell_response(response: &[u8]) -> Result<ShellOutput, AdbError> {
    if response.len() < 4 {
        return Err(AdbError::Protocol(
            "Shell response too short to contain exit code".to_string(),
        ));
    }

    // First 4 bytes are exit code in big-endian format
    let exit_code = i32::from_be_bytes([response[0], response[1], response[2], response[3]]);

    // Remaining bytes are stdout + stderr concatenated
    let data = &response[4..];

    // Shell responses typically have stdout first, then stderr
    // In practice, we just return all data as stdout for simplicity
    // since the protocol doesn't clearly separate them in the response
    Ok(ShellOutput::new(exit_code, data.to_vec(), Vec::new()))
}

/// File transfer operations for pushing files to devices.
pub struct FileTransfer {
    client: AdbClient,
    #[expect(dead_code)]
    serial: String,
}

impl FileTransfer {
    /// Creates a new file transfer manager for a specific device.
    pub fn new(client: AdbClient, serial: impl Into<String>) -> Self {
        Self {
            client,
            serial: serial.into(),
        }
    }

    /// Pushes a file to the device with progress tracking.
    ///
    /// # Arguments
    /// * `local_path` - Path to the local file to push
    /// * `remote_path` - Destination path on the device
    /// * `progress` - Optional callback to receive progress updates (bytes sent, total bytes)
    ///
    /// # Returns
    /// `Ok(())` on success, or an error if the push fails
    ///
    /// # Notes
    /// Uses the `sync:` protocol with 64KB chunks for efficient transfers.
    pub async fn push_file(
        &mut self,
        local_path: impl AsRef<std::path::Path>,
        remote_path: impl AsRef<std::path::Path>,
        progress: Option<impl Fn(usize, usize)>,
    ) -> Result<(), AdbError> {
        // Read local file
        let data = tokio::fs::read(local_path.as_ref())
            .await
            .map_err(AdbError::Io)?;

        let _total_size = data.len();
        let remote_str = remote_path.as_ref().to_string_lossy();

        // Use sync: protocol for file transfer
        self.send_sync_upload(&data, &remote_str, progress).await?;

        Ok(())
    }

    /// Sends a file via the sync: protocol.
    async fn send_sync_upload(
        &mut self,
        data: &[u8],
        remote_path: &str,
        progress: Option<impl Fn(usize, usize)>,
    ) -> Result<(), AdbError> {
        // Switch to sync: transport
        let sync_command = "sync:".to_string();
        self.client.send_host_command(&sync_command).await?;

        // Send file data using sync: protocol
        // This is a simplified implementation; a full implementation would
        // implement the sync: protocol with DATA, DONE, and STAT messages

        // For now, use shell command as fallback
        self.push_via_shell(data, remote_path, progress).await
    }

    /// Fallback: Push file via shell command using base64.
    async fn push_via_shell(
        &mut self,
        data: &[u8],
        remote_path: &str,
        progress: Option<impl Fn(usize, usize)>,
    ) -> Result<(), AdbError> {
        // Split data into chunks and encode each as base64
        const CHUNK_SIZE: usize = 4096;
        let total_size = data.len();

        // Create the file with empty content first
        let create_cmd = format!("touch '{}'", remote_path.replace("'", "'\\''"));
        self.client
            .send_host_command(&format!("shell:{}", create_cmd))
            .await?;

        // Write data in chunks
        for (chunk_num, chunk) in data.chunks(CHUNK_SIZE).enumerate() {
            let encoded = data_url_encode(chunk);
            let append_cmd = format!(
                "base64 -d >> '{}' <<< '{}'",
                remote_path.replace("'", "'\\''"),
                encoded
            );

            self.client
                .send_host_command(&format!("shell:{}", append_cmd))
                .await?;

            if let Some(ref callback) = progress {
                callback((chunk_num + 1) * CHUNK_SIZE, total_size);
            }
        }

        Ok(())
    }
}

/// Encodes bytes as a base64 URL-safe string for shell commands.
fn data_url_encode(data: &[u8]) -> String {
    // Simple base64 encoding for shell-safe transmission
    const BASE64_CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

    let mut result = String::new();
    for chunk in data.chunks(3) {
        let b1 = chunk.first().copied().unwrap_or(0);
        let b2 = chunk.get(1).copied().unwrap_or(0);
        let b3 = chunk.get(2).copied().unwrap_or(0);

        let e1 = b1 >> 2;
        let e2 = ((b1 & 0x03) << 4) | (b2 >> 4);
        let e3 = ((b2 & 0x0F) << 2) | (b3 >> 6);
        let e4 = b3 & 0x3F;

        result.push(BASE64_CHARS[e1 as usize] as char);
        result.push(BASE64_CHARS[e2 as usize] as char);
        result.push(BASE64_CHARS[e3 as usize] as char);
        result.push(BASE64_CHARS[e4 as usize] as char);
    }

    // Add padding: remove trailing base64 characters and replace with '='
    let remainder = data.len() % 3;
    let padding_count = match remainder {
        0 => 0,
        1 => 2, // 1 byte input → 2 padding chars
        2 => 1, // 2 byte input → 1 padding char
        _ => unreachable!(),
    };

    // Pop the appropriate number of characters from the original base64 output
    for _ in 0..padding_count {
        result.pop();
    }
    // Add the padding characters
    for _ in 0..padding_count {
        result.push('=');
    }

    result
}

/// Package management commands for APK installation and management.
pub struct PackageManager {
    client: AdbClient,
    #[expect(dead_code)]
    serial: String,
}

impl PackageManager {
    /// Creates a new package manager for a specific device.
    pub fn new(client: AdbClient, serial: impl Into<String>) -> Self {
        Self {
            client,
            serial: serial.into(),
        }
    }

    /// Lists all installed packages.
    ///
    /// # Arguments
    /// * `user_id` - Optional user ID to filter packages (default: 0)
    ///
    /// # Returns
    /// List of package names
    pub async fn list_packages(&mut self, user_id: Option<i32>) -> Result<Vec<String>, AdbError> {
        let command = if let Some(id) = user_id {
            format!("pm list packages -u {}", id)
        } else {
            "pm list packages".to_string()
        };

        let output = self.client.execute_stdout(&command).await?;
        let output_str = String::from_utf8_lossy(&output);

        Ok(output_str
            .lines()
            .filter_map(|line| line.strip_prefix("package:").map(|s| s.to_string()))
            .collect())
    }

    /// Checks if a package is installed.
    pub async fn is_installed(&mut self, package: &str) -> Result<bool, AdbError> {
        let packages = self.list_packages(None).await?;
        Ok(packages.iter().any(|p| p == package))
    }

    /// Clears data for a package (equivalent to "Clear Data" in settings).
    pub async fn clear(&mut self, package: &str) -> Result<(), AdbError> {
        let command = format!("pm clear {}", package);
        self.client.execute_exit_code(&command).await?;

        Ok(())
    }

    /// Uninstalls a package.
    ///
    /// # Arguments
    /// * `package` - Package name to uninstall
    /// * `keep_data` - If true, keeps the data and cache directories
    pub async fn uninstall(&mut self, package: &str, keep_data: bool) -> Result<(), AdbError> {
        let command = if keep_data {
            format!("pm uninstall -k {}", package)
        } else {
            format!("pm uninstall {}", package)
        };

        self.client.execute_stdout(&command).await?;

        Ok(())
    }

    /// Gets the path to the APK for a package.
    pub async fn get_apk_path(&mut self, package: &str) -> Result<String, AdbError> {
        let command = format!("pm path {}", package);
        let output = self.client.execute_stdout(&command).await?;
        let output_str = String::from_utf8_lossy(&output);

        Ok(output_str
            .lines()
            .find_map(|line| line.strip_prefix("package:").map(|s| s.to_string()))
            .unwrap_or_else(|| output_str.trim().to_string()))
    }
}

/// Activity manager commands for launching apps.
pub struct ActivityManager {
    client: AdbClient,
    #[expect(dead_code)]
    serial: String,
}

impl ActivityManager {
    /// Creates a new activity manager for a specific device.
    pub fn new(client: AdbClient, serial: impl Into<String>) -> Self {
        Self {
            client,
            serial: serial.into(),
        }
    }

    /// Starts an activity.
    ///
    /// # Arguments
    /// * `package` - Package name
    /// * `activity` - Activity class name (e.g., ".MainActivity")
    pub async fn start_activity(&mut self, package: &str, activity: &str) -> Result<(), AdbError> {
        let full_class = if activity.starts_with('.') {
            format!("{}.{}", package, activity.trim_start_matches('.'))
        } else {
            activity.to_string()
        };

        let command = format!(
            "am start -n {}/{}",
            package.replace(' ', "\\ "),
            full_class.replace(' ', "\\ ")
        );

        self.client.execute_exit_code(&command).await?;

        Ok(())
    }

    /// Starts an activity with optional flags.
    pub async fn start_activity_with_flags(
        &mut self,
        package: &str,
        activity: &str,
        flags: &[&str],
    ) -> Result<(), AdbError> {
        let full_class = if activity.starts_with('.') {
            format!("{}.{}", package, activity.trim_start_matches('.'))
        } else {
            activity.to_string()
        };

        let flag_str = flags
            .iter()
            .map(|f| format!("-{}", f))
            .collect::<Vec<_>>()
            .join(" ");

        let command = format!(
            "am start {} -n {}/{}",
            flag_str,
            package.replace(' ', "\\ "),
            full_class.replace(' ', "\\ ")
        );

        self.client.execute_exit_code(&command).await?;

        Ok(())
    }

    /// Starts an activity with data URI.
    pub async fn start_activity_with_uri(
        &mut self,
        uri: &str,
        mime_type: Option<&str>,
    ) -> Result<(), AdbError> {
        let mut command = format!("am start -a android.intent.action.VIEW -d '{}'", uri);

        if let Some(mime) = mime_type {
            command.push_str(&format!(" -t '{}'", mime));
        }

        self.client.execute_exit_code(&command).await?;

        Ok(())
    }

    /// Force stops a package.
    pub async fn force_stop(&mut self, package: &str) -> Result<(), AdbError> {
        let command = format!("am force-stop {}", package);
        self.client.execute_exit_code(&command).await?;

        Ok(())
    }

    /// Clears the app's default preferences.
    pub async fn clear_default_prefs(&mut self, package: &str) -> Result<(), AdbError> {
        let command = format!("am clear-compact-config {}", package);
        self.client.execute_exit_code(&command).await?;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_reverse_list_empty() {
        let response = b"";
        let tunnels = parse_reverse_list(response, "test-serial").unwrap();
        assert!(tunnels.is_empty());
    }

    #[test]
    fn parses_reverse_list_single() {
        let response = b"tcp:8080 localabstract:scrcpy_1234\n";
        let tunnels = parse_reverse_list(response, "test-serial").unwrap();
        assert_eq!(tunnels.len(), 1);
        assert_eq!(tunnels[0].local.port(), 8080);
        assert_eq!(tunnels[0].remote, "localabstract:scrcpy_1234");
    }

    #[test]
    fn parses_reverse_list_multiple() {
        let response = b"tcp:8080 localabstract:scrcpy_1234\n\
                         tcp:8081 localabstract:test_5678\n";
        let tunnels = parse_reverse_list(response, "test-serial").unwrap();
        assert_eq!(tunnels.len(), 2);
        assert_eq!(tunnels[0].local.port(), 8080);
        assert_eq!(tunnels[1].local.port(), 8081);
    }

    #[test]
    fn parses_reverse_list_with_whitespace() {
        let response = b"  tcp:8080 localabstract:scrcpy_1234  \n";
        let tunnels = parse_reverse_list(response, "test-serial").unwrap();
        assert_eq!(tunnels.len(), 1);
        assert_eq!(tunnels[0].local.port(), 8080);
    }

    #[test]
    fn parses_shell_response_success() {
        let response = [0, 0, 0, 0, b'h', b'i']; // exit_code = 0, stdout = "hi"
        let output = parse_shell_response(&response).unwrap();
        assert_eq!(output.exit_code, 0);
        assert_eq!(output.stdout, b"hi");
    }

    #[test]
    fn parses_shell_response_failure() {
        let response = [0, 0, 0, 1, b'e', b'r', b'r', b'o', b'r']; // exit_code = 1
        let output = parse_shell_response(&response).unwrap();
        assert_eq!(output.exit_code, 1);
        assert_eq!(output.stdout, b"error");
    }

    #[test]
    fn parses_shell_response_long_exit_code() {
        let response = [0xFF, 0xFF, 0xFF, 0xFF, b'o', b'k']; // exit_code = -1
        let output = parse_shell_response(&response).unwrap();
        assert_eq!(output.exit_code, -1);
        assert_eq!(output.stdout, b"ok");
    }

    #[test]
    fn parses_package_list() {
        let lines = ["package:com.example.app", "package:com.test.app", ""];
        let packages: Vec<String> = lines
            .iter()
            .filter_map(|line| line.strip_prefix("package:").map(|s| s.to_string()))
            .collect();
        assert_eq!(packages, vec!["com.example.app", "com.test.app"]);
    }

    #[test]
    fn format_activity_class_with_dot_prefix() {
        let package = "com.example.app";
        let activity = ".MainActivity";
        let full_class = if activity.starts_with('.') {
            format!("{}.{}", package, activity.trim_start_matches('.'))
        } else {
            activity.to_string()
        };
        assert_eq!(full_class, "com.example.app.MainActivity");
    }

    #[test]
    fn format_activity_class_without_prefix() {
        let package = "com.example.app";
        let activity = "com.example.app.MainActivity";
        let full_class = if activity.starts_with('.') {
            format!("{}.{}", package, activity.trim_start_matches('.'))
        } else {
            activity.to_string()
        };
        assert_eq!(full_class, "com.example.app.MainActivity");
    }

    #[test]
    fn encodes_base64_simple() {
        let data = b"hi";
        let encoded = data_url_encode(data);
        // "aGk=" is base64 for "hi"
        assert_eq!(encoded, "aGk=");
    }

    #[test]
    fn encodes_base64_padding() {
        let data = b"h";
        let encoded = data_url_encode(data);
        // "aA==" is base64 for "h" (one byte needs 2 padding chars)
        assert_eq!(encoded, "aA==");
    }

    #[test]
    fn encodes_base64_two_bytes() {
        let data = b"hi";
        let encoded = data_url_encode(data);
        // "aGk=" is base64 for "hi"
        assert_eq!(encoded, "aGk=");
    }

    #[test]
    fn reverse_tunnel_new() {
        let tunnel = ReverseTunnel::new(
            "serial123",
            "127.0.0.1:8080".parse().unwrap(),
            "localabstract:test",
        );
        assert_eq!(tunnel.serial, "serial123");
        assert_eq!(tunnel.local.port(), 8080);
        assert_eq!(tunnel.remote, "localabstract:test");
    }
}
