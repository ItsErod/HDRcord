# HDRcord

Keep **full Windows 11 HDR** on your monitor while screen sharing to Discord. HDRcord captures a monitor or window in HDR, tone-maps it on the GPU to a clean SDR window named **HDRcord Stream**, and relays audio so Discord viewers see and hear the share without the usual washed-out HDR mess.

## The problem

When Windows HDR is enabled, Discord often clips HDR frames above about 80 nits. Shares look blown out or washed out. Common workarounds (turning HDR off, dropping SDR brightness to 0, or building an OBS capture + projector + audio route) are clumsy and ruin your own HDR picture.

HDRcord leaves your display in HDR. You keep playing and browsing as usual. Discord only sees the tone-mapped **HDRcord Stream** window.

## Quick start

1. Download `HDRcord-Setup.exe` or the portable zip from [Releases](https://github.com/ItsErod/HDRcord/releases).
2. Launch HDRcord. Leave Windows HDR enabled.
3. Choose **Monitor** or **Window**, then pick the source.
4. Choose audio:
   - **Target App** for a single game or app window
   - **System minus Discord** for desktop audio without Discord voice echo
   - **Off** for video only
5. Click **Start**. The **HDRcord Stream** window opens.
6. In Discord, start Screen Share and select **HDRcord Stream**. Enable share audio if Discord asks.

Tone mapping defaults to **BT.2390**. ACES and Reinhard are available, along with exposure, saturation, FPS cap (30 / 60 / 120), and a cursor toggle.

## How it works

1. **Capture.** HDRcord uses Windows Graphics Capture. On an HDR display it requests 16-bit floating-point scRGB (`DXGI_FORMAT_R16G16B16A16_FLOAT`) so values above SDR white are preserved.
2. **SDR white.** It reads the display's Windows SDR Content Brightness (`DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL`) so desktop apps and SDR games land at the right level without a manual slider.
3. **Tone map.** A Direct3D 11 pixel shader converts HDR highlights to Rec.709 sRGB (`B8G8R8A8_UNORM`) in real time.
4. **Share window.** Discord captures the **HDRcord Stream** window. HDRcord windows use `SetWindowDisplayAffinity(..., WDA_EXCLUDEFROMCAPTURE)` so sharing the monitor HDRcord sits on does not create a mirror loop.
5. **Audio.** Discord window share captures audio from the shared process. HDRcord captures the target app (or system audio minus Discord) with Windows 11 WASAPI process loopback and plays that audio from the HDRcord process so Discord can pick it up.

No game injection, overlays, or DLL hooks are used. Capture is the same class of OS API that other desktop recorders use.

## Audio notes and Windows limits

Discord's application share records the **shared window's process**, not your speakers. HDRcord therefore becomes the audio source Discord hears.

To stop you from hearing the game twice, HDRcord briefly lowers the original app sessions in the Windows volume mixer to a near-silent level, captures that stream with gain compensation, and plays it once through HDRcord. Original session volumes are restored when you stop, and again the next time HDRcord starts if a previous run was interrupted.

Please keep **HDRcord unmuted** in Volume Mixer while sharing. Process loopback hears audio after session volume, so muting HDRcord would also mute what Discord receives.

Other limits:

- Exclusive-mode audio (some older games) may not appear in process loopback.
- **Target App** needs a window capture so HDRcord knows which process to record. If you capture a whole monitor with Target App selected, HDRcord falls back to **System minus Discord**.
- A small extra audio delay (tens of milliseconds) is normal because the sound is captured and played again for Discord.

## Anti-cheat

HDRcord does not inject into games, read game memory, or hook graphics APIs. It captures through Windows Graphics Capture and plays audio through WASAPI. That is the intended, anti-cheat-safe path for desktop capture. Always follow the rules of the game you are playing.

## Build from source

Requirements:

- Windows 11
- Visual Studio 2022 Build Tools with the MSVC toolchain
- Rust stable

```bat
cargo build --release
cargo test
```

The binary is `target\release\HDRcord.exe`. It uses Windows inbox components only (Win32, Direct3D 11, Windows Graphics Capture, WASAPI). No extra runtime installer is required.

GitHub Actions builds every pull request on `windows-latest`. Tags named `v*` publish a portable zip and `HDRcord-Setup.exe`.

## License

MIT. See [LICENSE](LICENSE).
