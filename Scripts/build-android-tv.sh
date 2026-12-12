#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

if [[ -n "${ANDROID_HOME:-}" ]]; then
    SDK_ROOT="$ANDROID_HOME"
elif [[ -d "$HOME/Library/Android/sdk" ]]; then
    SDK_ROOT="$HOME/Library/Android/sdk"
elif [[ -d "$HOME/Android/Sdk" ]]; then
    SDK_ROOT="$HOME/Android/Sdk"
else
    SDK_ROOT="$HOME/Library/Android/sdk"
fi

if [[ -n "${ANDROID_NDK_HOME:-}" ]]; then
    NDK_HOME="$ANDROID_NDK_HOME"
elif [[ -d "$SDK_ROOT/ndk" ]]; then
    NDK_HOME="$(find "$SDK_ROOT/ndk" -mindepth 1 -maxdepth 1 -type d | sort -V | tail -n 1)"
else
    NDK_HOME=""
fi

if [[ -n "${ANDROID_BUILD_TOOLS:-}" ]]; then
    BUILD_TOOLS="$ANDROID_BUILD_TOOLS"
elif [[ -d "$SDK_ROOT/build-tools" ]]; then
    BUILD_TOOLS="$(find "$SDK_ROOT/build-tools" -mindepth 1 -maxdepth 1 -type d | sort -V | tail -n 1)"
else
    BUILD_TOOLS=""
fi

ANDROID_PLATFORM="${ANDROID_PLATFORM:-31}"
PLATFORM_JAR="$SDK_ROOT/platforms/android-${ANDROID_PLATFORM}/android.jar"
if [[ ! -f "$PLATFORM_JAR" && -d "$SDK_ROOT/platforms" ]]; then
    PLATFORM_JAR="$(find "$SDK_ROOT/platforms" -mindepth 2 -maxdepth 2 -name android.jar | sort -V | tail -n 1 || true)"
fi

if [[ -z "${JAVA_HOME:-}" && -d "/opt/homebrew/opt/openjdk@17/libexec/openjdk.jdk/Contents/Home" ]]; then
    export JAVA_HOME="/opt/homebrew/opt/openjdk@17/libexec/openjdk.jdk/Contents/Home"
fi

export ANDROID_HOME="$SDK_ROOT"
export ANDROID_NDK_HOME="$NDK_HOME"
export PATH="$HOME/.cargo/bin:${JAVA_HOME:+$JAVA_HOME/bin:}$PATH"

ABI="${ANDROID_ABI:-armeabi-v7a}"
API_LEVEL="${ANDROID_MIN_SDK:-29}"
OUT_DIR="$ROOT_DIR/build/android"
STAGE_DIR="$OUT_DIR/stage"
KEYSTORE="${ANDROID_KEYSTORE:-$HOME/.android/myekraken-debug.keystore}"
APK_OUT="$OUT_DIR/MyeKrakenTV-${ABI}.apk"

if [[ ! -d "$NDK_HOME" ]]; then
    echo "ERROR: Android NDK not found under $SDK_ROOT/ndk (set ANDROID_NDK_HOME)." >&2
    exit 1
fi
if [[ ! -d "$BUILD_TOOLS" || ! -x "$BUILD_TOOLS/aapt2" ]]; then
    echo "ERROR: Android build-tools (aapt2, zipalign, apksigner) not found under $SDK_ROOT/build-tools." >&2
    exit 1
fi
if [[ ! -f "$PLATFORM_JAR" ]]; then
    echo "ERROR: Android platform android.jar not found under $SDK_ROOT/platforms." >&2
    exit 1
fi

CARGO_CMD=(cargo ndk)
if [[ "$(uname -s)" == "Darwin" && "$(uname -m)" == "x86_64" ]]; then
    if [[ "$(sysctl -n sysctl.proc_translated 2>/dev/null || echo 0)" == "1" ]]; then
        CARGO_CMD=(arch -arm64 cargo ndk)
    fi
fi

EXTRA_RUSTFLAGS="${RUSTFLAGS:-}"
if [[ "$ABI" == "armeabi-v7a" && "$EXTRA_RUSTFLAGS" != *"target-feature"* ]]; then
    EXTRA_RUSTFLAGS="${EXTRA_RUSTFLAGS:+$EXTRA_RUSTFLAGS }-C target-feature=+neon"
fi

echo "==> 1/5 Building libmyekraken_android.so ($ABI, API $API_LEVEL, release)"
rm -rf "$STAGE_DIR/lib"
mkdir -p "$OUT_DIR" "$STAGE_DIR/lib/$ABI"
RUSTFLAGS="$EXTRA_RUSTFLAGS" "${CARGO_CMD[@]}" \
    -t "$ABI" \
    -P "$API_LEVEL" \
    -o "$STAGE_DIR/lib" \
    --manifest-path "$ROOT_DIR/Cargo.toml" \
    build --release "$@"

echo "==> 2/5 Compiling Android resources and manifest via aapt2"
rm -rf "$OUT_DIR/res_compiled" "$OUT_DIR/unaligned.apk" "$OUT_DIR/aligned.apk"
mkdir -p "$OUT_DIR/res_compiled"
"$BUILD_TOOLS/aapt2" compile \
    --dir "$ROOT_DIR/packaging/android/res" \
    -o "$OUT_DIR/res_compiled/resources.zip"

"$BUILD_TOOLS/aapt2" link \
    -I "$PLATFORM_JAR" \
    --manifest "$ROOT_DIR/packaging/android/AndroidManifest.xml" \
    -R "$OUT_DIR/res_compiled/resources.zip" \
    --auto-add-overlay \
    -o "$OUT_DIR/unaligned.apk"

echo "==> 3/5 Packaging native library into APK"
(cd "$STAGE_DIR" && zip -q -0 -r "$OUT_DIR/unaligned.apk" lib/)

echo "==> 4/5 Aligning APK (4-byte + 4096-byte page alignment for .so)"
"$BUILD_TOOLS/zipalign" -f -p 4 "$OUT_DIR/unaligned.apk" "$OUT_DIR/aligned.apk"

echo "==> 5/5 Signing APK with local debug keystore ($KEYSTORE)"
mkdir -p "$(dirname "$KEYSTORE")"
if [[ ! -f "$KEYSTORE" ]]; then
    keytool -genkeypair \
        -v \
        -keystore "$KEYSTORE" \
        -storepass android \
        -alias myekrakendebug \
        -keypass android \
        -keyalg RSA \
        -keysize 2048 \
        -validity 10000 \
        -dname "CN=MyeKraken TV Dev,O=MyeKraken,C=US"
fi

"$BUILD_TOOLS/apksigner" sign \
    --ks "$KEYSTORE" \
    --ks-key-alias myekrakendebug \
    --ks-pass pass:android \
    --key-pass pass:android \
    --out "$APK_OUT" \
    "$OUT_DIR/aligned.apk"

"$BUILD_TOOLS/apksigner" verify --verbose "$APK_OUT" >/dev/null
ls -lh "$APK_OUT"
echo "Built and verified: $APK_OUT"
