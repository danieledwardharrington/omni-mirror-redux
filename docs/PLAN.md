# Omni Mirror — Phased Native Rust Implementation Plan

This roadmap transitions **Omni Mirror** from the archived Electron prototype in `legacy/` to a full open-source (**MIT OR Apache-2.0**), cross-platform (**macOS, Windows, Linux**) native Rust application.

---

## Phase Status Overview

- **Phase 0 (Workspace & Repo Bootstrap):** Workspace crates, lint rules (`clippy.toml`), licenses (`LICENSE-MIT`, `LICENSE-APACHE`), `vcpkg.json`, `AGENTS.md`, and CI workflow scaffolded. *Remaining per-machine prerequisite:* install local Rust/Clang/FFmpeg toolchain and verify green build.
- **Phase 1–7:** Ready for incremental execution (one numbered task per agent turn).

---

## Phase 0: Environment, Repo Hygiene & Workspace Verification
- **Already completed in repo:**
  - Git initialized on `main`; legacy Electron prototype moved to `legacy/`; `scrcpy-server.jar` (`5.0.1`) moved to `assets/scrcpy-server.jar`; broken `bin/adb` removed.
  - Cargo workspace (`omni-adb`, `omni-scrcpy`, `omni-media`, `omni-ui`, `omni-app`) scaffolded with `iced = "0.14"` (`daemon` multi-window stub), `MaterialPalette` Dark/Light tokens, and `.github/workflows/ci.yml`.
- **Remaining setup on local dev machine:**
  1. Install Rust via `rustup`, `LLVM/Clang` (for `bindgen`), and FFmpeg (`vcpkg` on Windows, `brew install ffmpeg pkg-config` on macOS, or `libav*-dev` + `libasound2-dev` + `libxkbcommon-dev` + `libwayland-dev` on Linux).
  2. Run `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, and `cargo check --workspace --all-features`.
  3. Run `cargo run -p omni-app` to verify the multi-window Material shell opens cleanly.

---

## Phase 1: `omni-adb` — Async ADB Protocol Client & Managed Fallback
**Goal:** Replace CLI shelling with a non-blocking ADB smart-socket client (`127.0.0.1:5037`) that coexists with Android Studio and powers live device discovery, wireless pairing, and file sync.

1. **Smart-Socket Wire Client (`crates/omni-adb/src/transport.rs`):**
   - Implement length-prefixed ADB framing (`4-hex-byte` ASCII length + payload, `OKAY` / `FAIL` status parsing) over `tokio::net::TcpStream`.
   - Implement `ensure_server_running()`: probe `127.0.0.1:5037`; on `ConnectionRefused`, find `adb` on `PATH` or `assets/platform-tools/<os>/adb(.exe)` and run `start-server` with `Command::new` arg arrays.
2. **Live Device Tracking (`crates/omni-adb/src/tracker.rs`):**
   - Stream `host:track-devices` continuously, emitting `DeviceEvent::Updated(Vec<DeviceInfo>)`.
   - Preserve `Device`, `Unauthorized`, `Offline`, and `Recovery` states instead of hiding unauthorized phones.
   - Fetch device properties asynchronously (`ro.product.manufacturer`, `ro.product.marketname`, `ro.product.model`, `ro.build.version.release`, `wm size`, Wi-Fi IP via `ip route`/`ip addr`).
3. **Targeted Tunneling & App Commands (`crates/omni-adb/src/commands.rs`):**
   - `reverse_forward(serial, remote, local)` and `reverse_kill(serial, remote)` scoped strictly to the session socket (never `--remove-all`).
   - Async `shell`, `push_file`, `install_apk` (streaming install progress/status), and package management queries (`pm list packages -f`, `pm clear`, `pm uninstall`, `am start`).
4. **Wireless ADB & mDNS (`crates/omni-adb/src/wireless.rs`):**
   - Legacy `tcpip 5555` + `host:connect`.
   - Android 11+ `adb pair <ip:port> <code>` and `mdns-sd` discovery for `_adb-tls-connect._tcp.local.` and `_adb-tls-pairing._tcp.local.`.
5. **Native ADB `sync:` Protocol (`crates/omni-adb/src/sync.rs`):**
   - Implement `LIST`, `STAT`, `SEND` (64 KB `DATA` chunks + `DONE` mtime), and `RECV` with byte-progress and cancellation channels.
- **Exit Gate:** Mock TCP ADB server unit tests covering framing, `track-devices` transitions, `FAIL` errors, and `sync:` `LIST`/`SEND`/`RECV` chunking.

---

## Phase 2: `omni-scrcpy` — Unified `scrcpy-server 5.0.1` Session & Bidirectional Control
**Goal:** Run one isolated `scrcpy-server 5.0.1` instance per device using ephemeral ports (`127.0.0.1:0`), compressed audio, and bidirectional control.

1. **Session Lifecycle (`crates/omni-scrcpy/src/session.rs`):**
   - Bind `TcpListener::bind("127.0.0.1:0")`, ensure `assets/scrcpy-server.jar` is pushed to `/data/local/tmp/scrcpy-server.jar`, configure targeted `reverse_forward`, and spawn one unified server (`video=true`, `audio=true`, `control=true`, `audio_codec=opus`, `video_codec=h264|h265|av1`, `cleanup=true`).
   - Bound stderr log retention (`VecDeque<String>`); ensure `Drop`/shutdown kills server and removes only this session's reverse tunnel.
2. **Stream Demuxer (`crates/omni-scrcpy/src/demux.rs`):**
   - Use `bytes::BytesMut` without O(N²) reallocations.
   - Verify exact `5.0.1` handshake bytes for unified video + audio sockets (comparing against the 80-byte video / 68-byte audio layouts observed in `legacy/main.js` and `send_dummy_byte` behavior).
   - Parse 12-byte frame headers (`is_config`, `is_keyframe`, 62-bit `pts_us`, `payload_size`), cache SPS/PPS/VPS parameter sets, and emit typed `VideoPacket` and `AudioPacket` streams.
3. **Bidirectional Control (`crates/omni-scrcpy/src/control.rs`):**
   - Outbound `ControlMessage` serializer: touch (`DOWN`/`MOVE`/`UP`/`POINTER_DOWN`/`POINTER_UP`), scroll, keycode, text injection, `BACK_OR_SCREEN_ON`, expand/collapse notifications, rotate, display power, `SET_CLIPBOARD`, and UHID keyboard registration/input.
   - Inbound `DeviceMessage` reader loop handling phone-to-desktop clipboard updates and ACKs.
- **Exit Gate:** Golden-byte unit tests for all control/device messages and header parsing + live smoke test receiving H.264 + Opus packets and clipboard events from a connected device.

---

## Phase 3: `omni-media` — Hardware Decode, `wgpu` Viewport, `cpal` Audio & MP4 Muxer
**Goal:** Decode streams with hardware acceleration where available, render frames on GPU via `wgpu`, play low-latency audio via `cpal`, and mux recordings locally.

1. **Video Decoder (`crates/omni-media/src/video_decoder.rs`):**
   - Enable `ffmpeg` feature in `omni-media` by default (once local FFmpeg builds cleanly).
   - Decode `H264` / `HEVC` / `AV1` via `ffmpeg-next`, probing `videotoolbox` (macOS), `d3d11va` (Windows), and `vaapi`/`vulkan` (Linux) with clean software fallback.
   - Emit `DecodedVideoFrame` (`NV12`/`YUV420P` planes, live `width`/`height`, `pts_us`) and maintain a snapshot hook for instant PNG screenshot export (file + clipboard via `arboard`).
2. **`wgpu` Shader Widget (`crates/omni-media/src/video_renderer.rs`):**
   - Implement `iced::widget::shader::Program` uploading planar YUV textures and converting YUV -> sRGB in WGSL.
3. **Audio Engine (`crates/omni-media/src/audio.rs`):**
   - Decode `Opus`/`AAC` packets via `ffmpeg-next` + `libswresample` into interleaved `f32` 48 kHz stereo `ringbuf`, consumed by `cpal` with volume/mute control and adaptive latency drift trimming (~80 ms target ceiling).
4. **Local MP4 Muxer (`crates/omni-media/src/recorder.rs`):**
   - Remux incoming compressed video + audio packets directly to local `.mp4` / `.mkv` via `libavformat` (waiting for first keyframe + extradata, rebasing timestamps to zero, zero re-encoding, unlimited duration).
- **Exit Gate:** Automated test remuxing sample H.264 + Opus packets into a playable `.mp4` probed via `libavformat`; ring-buffer drift unit tests; windowed playback smoke test.

---

## Phase 4: `omni-ui` — Material Design 3 System & Dual-Mode Shell
**Goal:** Build a clean, emoji-free, dark-first Material Design 3 UI library with Light Mode and Studio/Lean layouts.

1. **Fonts & Iconography (`crates/omni-ui/src/icons.rs`):**
   - Bundle `assets/fonts/MaterialSymbolsRounded.ttf` plus clean sans/mono fonts (`Inter` / `JetBrains Mono` or OS fallback). Expose a typed `Icon` enum — zero emojis anywhere.
2. **M3 Components (`crates/omni-ui/src/widgets/`):**
   - Navigation Rail, Device List Card (USB/Wireless badge, `Unauthorized` unlock banner), Tonal/Filled/Icon Action Buttons with shortcut hints, Custom Dropdown & Segmented Controls, Progress Bar, Snackbar queue, and Modal Dialogs (Wireless Pairing, Settings).
3. **Studio & Lean Layouts (`crates/omni-ui/src/layouts/`):**
   - **Studio (Default):** Navigation Rail + collapsible Device Sidebar + Primary Mirror Stage + Contextual Right/Bottom Drawer (`Files`, `Apps`, `Stream`).
   - **Lean Mode:** Collapses chrome to fit the phone viewport tightly with a compact auto-hiding/collapsible control pill.
- **Exit Gate:** Widget showcase/tests exercising Dark & Light palettes and Studio & Lean layouts across narrow/tall/4K sizes with zero clipped buttons and CI grep check confirming zero emojis.

---

## Phase 5: `omni-app` — Multi-Window Mirroring, Input Mapping & Clipboard Sync
**Goal:** Wire the `iced::daemon` multi-window workspace, exact input scaling, capture tools, and drag-and-drop.

1. **Multi-Window Orchestration (`crates/omni-app/src/window_manager.rs`):**
   - Hub Window + multiple concurrent `MirrorWindow` instances (each bound to its own `ScrcpySession` on ephemeral ports).
   - Support docking a phone inside the Studio Stage or popping it out into an independent OS window (`Always on Top`, aspect-ratio fit, borderless toggle).
   - Live `track-devices` integration, `unauthorized` onboarding prompt, USB -> Wi-Fi migration, and Android 11+ pairing modal (`pair ip:port code` + mDNS list).
2. **Input & Gesture Mapping (`crates/omni-app/src/input.rs`):**
   - Map pointer coordinates strictly to the **rendered video viewport rectangle** using live `DecodedVideoFrame` dimensions (eliminating auto-rotation desync and border offsets).
   - Support touch/drag, wheel scroll, right-click Back, `Alt`+drag pinch-to-zoom with subtle vector rings, IME (`Ime::Commit`), OS-aware shortcuts (`Cmd` vs `Ctrl`), and optional UHID physical keyboard mode.
3. **Bidirectional Clipboard, Drag-and-Drop & Capture:**
   - Bidirectional clipboard sync (`arboard` <-> `DeviceMessage::Clipboard`) with echo prevention.
   - Drag-and-drop `.apk` install or `sync::send` upload with progress snackbars.
   - Screenshot (save + copy to clipboard) and local MP4 recording with `MM:SS` indicator.
- **Exit Gate:** Concurrent two-device mirroring test (Studio + Pop-out), auto-rotation touch accuracy test, bidirectional clipboard test, and 10-second local MP4 + audio verification.

---

## Phase 6: File Explorer, App Manager, Settings & Virtual Displays
**Goal:** Complete the Vysor-class productivity workflows in the Studio Inspector Drawer.

1. **File Explorer (`crates/omni-app/src/views/files.rs`):**
   - Directory navigation on `/storage/emulated/0`, breadcrumbs, sorting/filtering, multi-file upload/download with progress & cancellation, folder creation, and delete confirmation.
2. **App Manager (`crates/omni-app/src/views/apps.rs`):**
   - Package list (`pm list packages -f`, User vs. System toggle, search), Launch, Install `.apk`, Pull `.apk`, Clear Data, and Uninstall.
3. **Persistent Settings (`crates/omni-app/src/config.rs`):**
   - Persist TOML config via `directories::ProjectDirs` (theme, Studio/Lean default, codec/FPS/bitrate, capture save folder, clipboard sync, stay awake, UHID mode, optional bezel frame).
4. **Power-User Extras (P2):**
   - Virtual Display launcher (`new_display=WxH/DPI` + `--start-app`) and filtered `adb logcat` drawer.
- **Exit Gate:** Checksum-verified file upload/download test, APK install/launch/uninstall cycle, and settings persistence across restart.

---

## Phase 7: Packaging, Vector Branding & Release Automation
**Goal:** Ship signed/packaged installers for macOS, Windows, and Linux.

1. **Vector App Icon:** Replace `assets/branding/icon-legacy.png` with an original Material-inspired Android mirroring SVG icon exported to `.icns`, `.ico`, and `.png` sizes.
2. **Release Workflows (`.github/workflows/release.yml`):** Bundle `assets/scrcpy-server.jar`, per-OS Google `platform-tools` (`adb`), and LGPL FFmpeg dynamic libs via `cargo-packager` into `.dmg`, `.msi`/`.exe`, and `.AppImage`/`.deb`.
3. **System Tray & Diagnostics:** Add `tray-icon` quick actions and log rotation in app data directory.
- **Exit Gate:** Release builds pass and smoke-test cleanly across Windows, macOS, and Linux.
