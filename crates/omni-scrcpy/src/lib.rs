//! `scrcpy-server` 5.0.1 session orchestration, stream demuxing, and bidirectional control.

use thiserror::Error;

/// Version expected by the bundled `assets/scrcpy-server.jar` binary.
pub const SCRCPY_SERVER_VERSION: &str = "5.0.1";

/// Errors produced by `scrcpy-server` lifecycle or binary protocol framing.
#[derive(Debug, Error)]
pub enum ScrcpyError {
    /// Underlying ADB operation failed while preparing or tearing down a session.
    #[error("ADB error during scrcpy session: {0}")]
    Adb(#[from] omni_adb::AdbError),

    /// Received malformed header or packet framing from `scrcpy-server`.
    #[error("malformed scrcpy stream packet: {0}")]
    MalformedPacket(String),

    /// Network socket error on video, audio, or control channel.
    #[error("scrcpy socket error: {0}")]
    Io(#[from] std::io::Error),
}

/// Supported video codecs advertised to `scrcpy-server`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoCodec {
    H264,
    H265,
    Av1,
}

impl VideoCodec {
    /// Returns the CLI parameter value accepted by `scrcpy-server`.
    pub fn as_server_arg(self) -> &'static str {
        match self {
            Self::H264 => "h264",
            Self::H265 => "h265",
            Self::Av1 => "av1",
        }
    }
}

/// Supported audio codecs advertised to `scrcpy-server`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioCodec {
    Opus,
    Aac,
    Raw,
}

impl AudioCodec {
    /// Returns the CLI parameter value accepted by `scrcpy-server`.
    pub fn as_server_arg(self) -> &'static str {
        match self {
            Self::Opus => "opus",
            Self::Aac => "aac",
            Self::Raw => "raw",
        }
    }
}

/// Decoded 12-byte scrcpy frame packet header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameMeta {
    pub is_config: bool,
    pub is_keyframe: bool,
    pub pts_us: u64,
    pub payload_size: u32,
}

/// Parses a 12-byte big-endian scrcpy frame header into [`FrameMeta`].
pub fn parse_frame_meta(header: &[u8; 12]) -> FrameMeta {
    let pts_and_flags = u64::from_be_bytes([
        header[0], header[1], header[2], header[3], header[4], header[5], header[6], header[7],
    ]);
    let payload_size = u32::from_be_bytes([header[8], header[9], header[10], header[11]]);
    let is_config = (pts_and_flags & (1_u64 << 63)) != 0;
    let is_keyframe = (pts_and_flags & (1_u64 << 62)) != 0;
    let pts_us = pts_and_flags & ((1_u64 << 62) - 1);

    FrameMeta {
        is_config,
        is_keyframe,
        pts_us,
        payload_size,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_keyframe_and_pts_flags() {
        let pts = 123_456_u64;
        let flags = (1_u64 << 62) | pts;
        let mut header = [0_u8; 12];
        header[..8].copy_from_slice(&flags.to_be_bytes());
        header[8..12].copy_from_slice(&4096_u32.to_be_bytes());

        let meta = parse_frame_meta(&header);
        assert!(!meta.is_config);
        assert!(meta.is_keyframe);
        assert_eq!(meta.pts_us, pts);
        assert_eq!(meta.payload_size, 4096);
    }
}
