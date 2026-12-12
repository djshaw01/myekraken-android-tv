# MyeKraken for Android TV / Google TV

MyeKraken TV is a standalone Android TV / Google TV frontend for [MyeKraken](https://github.com/djshaw01/myekraken). It pulls the shared Rust audio analyzer (`myekraken-core`) and `wgpu` compute visualizer (`myekraken-render`) directly from the upstream MyeKraken repository by pinned commit and packages them with an Android `NativeActivity` shell into a sideloadable APK. No Gradle install or Android Studio project is required to build it.

An optional, opt-in `airplay` Cargo feature adds unofficial, uncertified AirPlay 2-compatible audio input via the third-party MIT-licensed [`openairplay2`](https://crates.io/crates/openairplay2) and [`mdns-sd`](https://crates.io/crates/mdns-sd) crates for personal local-network use.

> **Trademark and Licensing Notice:** AirPlay is a trademark of Apple Inc., registered in the U.S. and other countries. MyeKraken TV is an independent open-source project and is not affiliated with, endorsed by, or MFi-licensed by Apple Inc. The `airplay` feature is disabled by default (`default = []`), relies on the third-party `openairplay2` crate for personal LAN interoperability, and is intended only for self-built local installations. No prebuilt Android TV APKs are distributed through GitHub Releases or app stores.

## Hardware and OS Requirements

- **TV / Streaming Box:** Android TV or Google TV running **Android 10 (API 29) or newer** with **Vulkan 1.1** and **Vulkan compute** support.
- **CPU ABI:** Either **32-bit `armeabi-v7a`** (common on MediaTek-based Sony Bravia, TCL, and Hisense TVs even when the SoC has 64-bit ARMv8 cores) or **64-bit `arm64-v8a`** (common on Nvidia Shield TV and newer dedicated streamers). You will check your TV's exact ABI in Step 2 before compiling.
- **Build Host:** macOS or Linux with Rust 1.88+ (`rustup`), Java 17+ (`keytool` / `sdkmanager`), `zip`, `adb`, `cargo-ndk`, and Android SDK command-line tools (platform API 31+, `build-tools`, and NDK r27).

Tested on a Sony Bravia (MediaTek MT5895, Mali-G52, Android 12, 32-bit `armeabi-v7a`) at 56 to 60 FPS in `540p (960x540)` mode and locked 60 FPS in `Retro (400x225)` mode.

---

## Step 1: Enable Developer Options and ADB on Your TV

Menus vary slightly between Google TV and older Android TV builds.

1. **Unlock Developer Options**
   - **Google TV:** Open **Settings -> System -> About**, scroll to **Android TV OS build**, and press **Select / OK** 7 times until the TV reports that you are a developer.
   - **Older Android TV:** Open **Settings -> Device Preferences -> About**, scroll to **Build**, and press **Select / OK** 7 times.
2. **Enable Debugging**
   - Go back one menu to **Developer options** and turn on **USB debugging**. On Sony Bravia and most Android TV models, this also opens ADB over TCP port `5555` on your local network.
   - If your TV displays a separate **Network debugging** or **Wireless debugging** toggle, turn that on as well and note the port it reports.
3. **Find the TV's IP Address**
   - Open **Settings -> Network & Internet**, select your active Wi-Fi or Ethernet connection, and record the IPv4 address (for example, `192.168.1.50`).

---

## Step 2: Install Build Tools and Probe Your TV

### Install Host Prerequisites (macOS with Homebrew)

Run these commands on your build machine. On Apple Silicon Macs running inside a Rosetta shell, prefix `brew` with `arch -arm64`.

```text
brew install --cask android-platform-tools android-commandlinetools
brew install openjdk@17
cargo install cargo-ndk --locked
```

Install Android platform API 31, build-tools, and NDK r27 into your SDK root (`~/Library/Android/sdk` on macOS, or `~/Android/Sdk` on Linux):

```text
mkdir -p "$HOME/Library/Android/sdk"
JAVA_HOME="/opt/homebrew/opt/openjdk@17/libexec/openjdk.jdk/Contents/Home" \
  sdkmanager --sdk_root="$HOME/Library/Android/sdk" \
  "platforms;android-31" "build-tools;34.0.0" "ndk;27.2.12479018"
```

### Connect to the TV Over ADB

Replace `<TV_IP>` with your TV's IPv4 address:

```text
adb connect <TV_IP>:5555
```

Look at your TV screen for the **"Allow USB debugging?"** dialog, check **Always allow from this computer**, and select **OK**. Then confirm the device shows as `device` (not `unauthorized`):

```text
adb devices -l
```

### Check Your TV's ABI and Vulkan Support

```text
adb -s <TV_IP>:5555 shell getprop ro.product.cpu.abilist
adb -s <TV_IP>:5555 shell getprop ro.build.version.sdk
adb -s <TV_IP>:5555 shell pm list features | grep vulkan
```

Check the first output line carefully:
- If `abilist` lists **`arm64-v8a`**, install the 64-bit Rust target: `rustup target add aarch64-linux-android`
- If `abilist` lists only **`armeabi-v7a,armeabi`** (no 64-bit ABI), install the 32-bit Rust target: `rustup target add armv7-linux-androideabi`

Also verify that `pm list features` prints `android.hardware.vulkan.compute` and `android.hardware.vulkan.version` of at least `4198400` (Vulkan 1.1.0) and that `ro.build.version.sdk` is `29` or higher.

---

## Step 3: Build and Sign Your APK

From the repository root, run `Scripts/build-android-tv.sh` with `ANDROID_ABI` set to match Step 2.

Default standalone visualizer build (32-bit `armeabi-v7a`, no optional third-party network audio plugins):

```text
./Scripts/build-android-tv.sh
```

Opt-in build with the unofficial AirPlay 2-compatible audio plugin (`openairplay2` + `mdns-sd`):

```text
./Scripts/build-android-tv.sh --features airplay
```

For 64-bit `arm64-v8a` TVs and streaming boxes (with or without `--features airplay`):

```text
ANDROID_ABI=arm64-v8a ./Scripts/build-android-tv.sh --features airplay
```

### What the Build Script Does

1. Compiles this crate (`Cargo.toml`, pulling `myekraken-core` and `myekraken-render` from `djshaw01/myekraken`) into `libmyekraken_android.so` with `cargo-ndk` (enabling ARM NEON on `armeabi-v7a`).
2. Compiles `packaging/android/AndroidManifest.xml`, strings, icon, and the 320x180 Google TV Leanback banner with `aapt2`. Because the app uses Android's built-in `android.app.NativeActivity` (`android:hasCode="false"`), no Java/Kotlin compilation is needed.
3. Stores the `.so` uncompressed (`zip -0`) and page-aligns it (`zipalign -p 4`) for Android 12+ direct memory mapping.
4. Signs the APK with a local self-signed RSA debug keystore at `~/.android/myekraken-debug.keystore` (generated automatically on first build and never committed to Git). Override this path with `ANDROID_KEYSTORE=/path/to/your.keystore`.

The finished APK is written to `build/android/MyeKrakenTV-<ABI>.apk`.

---

## Step 4: Sideload and Launch

Install the APK onto your TV over ADB (`-r` replaces any previous build while preserving local app data):

```text
adb -s <TV_IP>:5555 install -r build/android/MyeKrakenTV-armeabi-v7a.apk
```

Launch MyeKraken TV immediately from ADB, or open **MyeKraken TV** from your TV's Apps row with the remote:

```text
adb -s <TV_IP>:5555 shell am start -n com.myekraken.tv/android.app.NativeActivity
```

You can disconnect your computer after installing; the app remains installed in your TV's launcher.

---

## Step 5: Optional Unofficial AirPlay 2-Compatible Audio Input

When compiled with `--features airplay`, MyeKraken TV enables `src/airplay.rs`, which wraps the third-party `openairplay2` crate on TCP port **`7070`** and advertises **`MyeKraken TV`** over mDNS (`_airplay._tcp.local.`). Using port `7070` prevents conflicts with smart TVs that already run built-in AirPlay on port `7000`.

### How Device Keys and Passwords Stay Private

No personal keys, device IDs, or passwords are stored in the repository or compiled into the APK:

- **Per-device identity:** On first launch, your TV generates its own random `Ed25519` keypair and `pi` UUID and saves them with `0600` (owner-only) permissions inside Android's private app directory (`/data/user/0/com.myekraken.tv/files/airplay-identity`). A unique locally-administered MAC (`deviceid`) is derived from that keypair so it does not collide with the TV's built-in services.
- **Transient pairing by default:** Out of the box, the plugin uses transient pairing so Apple devices on your local network can select **MyeKraken TV** in the audio output picker and stream audio immediately.
- **Optional private password, custom name, or custom port:** Create a local plain-text file on your computer (outside Git) named `myekraken_airplay.conf`:

```text
name=Living Room Kraken
port=7070
password=your-private-password
```

Push it to your TV over ADB and restart the app:

```text
adb -s <TV_IP>:5555 push myekraken_airplay.conf /data/local/tmp/myekraken_airplay.conf
```

When `password` is set, the receiver advertises password-required pairing so iOS and macOS prompt for your password before connecting. The password value is never logged.

### Streaming Audio

1. Launch **MyeKraken TV** on the TV.
2. On an iPhone, iPad, or Mac on the same LAN, open the audio output picker and select **MyeKraken TV**.
3. Play audio from Music, Spotify, YouTube, or any compatible app. Audio plays through the TV speakers via Android AAudio while feeding full-scale stereo PCM into MyeKraken's FFT and waveform pipeline. Remote volume adjusts speaker loudness without starving the visualizer.

### Swapping or Adding Audio Plugins

`src/audio.rs` defines the `TvAudioInput` trait (`source_label`, `is_streaming`, `is_muted`, `set_muted`, `set_paused`, `stop`). `AirPlayReceiverInput` in `src/airplay.rs` is one opt-in implementation behind the `airplay` Cargo feature. Additional inputs (such as a LAN PCM receiver or a USB microphone) can be added as separate modules implementing `TvAudioInput`.

---

## Step 6: TV Remote Controls

If you forget any shortcut while using the app, **hold OK / Center** for half a second to bring up the on-screen Remote Help card.

| Remote Button | Action |
| :--- | :--- |
| **OK / Center (tap)** | Randomize visual preset |
| **OK / Center (hold ~0.5 s)** | Cycle overlays: **Help -> Diagnostics -> Hidden** |
| **D-Pad Right / Left** | Next **Wave** effect (12) / Next **Feedback** effect (10) |
| **D-Pad Up / Down** | Next **Color Palette** (12) / Next **Translation Map** (7) |
| **Play/Pause** (or **Green** / **1**) | Cycle render resolution (`540p` -> `720p` -> `1080p` -> `Retro 400x225`) |
| **CH+** / **Media Next** | Next **Display Transform** (9 symmetries) |
| **CH-** / **Media Prev** | Toggle 15-second automatic preset cycling |
| **Info** / **Blue** / **0** | Toggle **Diagnostics HUD** (FPS, GPU, sim format, 32-band FFT, Now Playing) |
| **Menu** / **Guide** / **Yellow** / **9** | Toggle **Remote Help** overlay |
| **Red** / **2** | Mute / unmute TV speaker output (visuals continue) |
| **Back** | Hide active overlay; press again when hidden to exit |

---

## Troubleshooting

- **`INSTALL_FAILED_NO_MATCHING_ABIS`:** The APK ABI does not match your TV. Re-check `ro.product.cpu.abilist` from Step 2 and rebuild with `ANDROID_ABI=armeabi-v7a` or `ANDROID_ABI=arm64-v8a`.
- **`adb devices` shows `unauthorized`:** Accept the RSA debugging prompt on the TV screen, or run `adb disconnect` and `adb connect <TV_IP>:5555` again.
- **`MyeKraken TV` does not appear in the audio picker:**
  - Confirm you built with `--features airplay` (the `airplay` feature is disabled by default).
  - Verify your TV and Apple device are on the same subnet and that router **AP / client isolation** or guest-network isolation is disabled for mDNS (`224.0.0.251:5353`).
  - From a Mac on the same network, verify Bonjour advertisement with `dns-sd -B _airplay._tcp local.` and lookup with `dns-sd -L "MyeKraken TV" _airplay._tcp local.`.
- **Inspect live TV logs:** View GPU adapter info, simulation format (`R16Float` vs `Rgba16Float`), audio plugin events, unhandled remote keycodes, and 2-second FPS telemetry:

```text
adb -s <TV_IP>:5555 logcat -s MyeKrakenTV
```

---

## License

MyeKraken TV is licensed under the [MIT License](LICENSE).
