# Omni Mirror

Open-source (**MIT OR Apache-2.0**), cross-platform (**macOS, Windows, Linux**) native Rust desktop client for Android screen mirroring, control, file transfers, and app management powered by `scrcpy-server` (`5.0.1`) and ADB.

> **Project Status:** Currently in **Phase 0** (Cargo workspace initialized; legacy Electron prototype archived under `legacy/`). See [docs/PLAN.md](docs/PLAN.md) and [AGENTS.md](AGENTS.md) for the full phased roadmap.

## Workspace Layout

- `crates/omni-adb` — Asynchronous ADB smart-socket client, live `track-devices`, wireless pairing, and `sync:` file transfer
- `crates/omni-scrcpy` — Unified `scrcpy-server 5.0.1` session orchestration and bidirectional binary control protocol
- `crates/omni-media` — FFmpeg hardware video decoding, `wgpu` YUV-to-RGB shader rendering, `cpal` audio playback, and local MP4 muxing
- `crates/omni-ui` — Material Design 3 theme engine (dark default + light mode) and Studio / Lean layouts
- `crates/omni-app` — Multi-window `iced::daemon` application binary

## Prerequisites

1. **Rust Toolchain:** Install stable Rust via [rustup](https://rustup.rs/) (`rust-toolchain.toml` configures `stable`, `rustfmt`, and `clippy`).
2. **Android Platform Tools (`adb`):** Available on `PATH` (or placed under `assets/platform-tools/<os>/`).
3. **FFmpeg + Clang (for `--features omni-media/ffmpeg`):**
   - **Windows:** Install LLVM/Clang + Visual Studio C++ Build Tools + `vcpkg`, set `VCPKG_ROOT`, and run `vcpkg install --triplet x64-windows-static-md --x-install-root=%VCPKG_ROOT%\installed` (with `VCPKG_DEFAULT_TRIPLET=x64-windows-static-md`).
   - **macOS:** `brew install ffmpeg pkg-config`
   - **Ubuntu/Debian:** `sudo apt-get install -y clang pkg-config libavcodec-dev libavformat-dev libswresample-dev libswscale-dev libavutil-dev libasound2-dev libfontconfig1-dev libxkbcommon-dev libwayland-dev`

## Build & Verify

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo run -p omni-app
```

To check linking against native FFmpeg libraries:

```bash
cargo check --workspace --all-features
```
