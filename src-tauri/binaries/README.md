# External Sidecar Binaries

Place Windows FFmpeg / ffprobe binaries here before configuring `bundle.externalBin` in `src-tauri/tauri.conf.json`:

- `ffmpeg-x86_64-pc-windows-msvc.exe`
- `ffprobe-x86_64-pc-windows-msvc.exe`

Download prebuilt releases from <https://github.com/BtbN/FFmpeg-Builds>:
- Choose `lgpl` if distributing a closed-source app (uses hardware encoders like `h264_nvenc`).
- Choose `gpl` if `libx264` CPU fallback is required and GPL terms are acceptable.
