#!/usr/bin/env bash
# Build RoomGuard with the official Android SDK and NDK. Keep the release signing key out of
# the repository and provide it separately when building a distributable APK.
set -euo pipefail
repo=$(cd "$(dirname "$0")/.." && pwd)
sdk=${ROOMGUARD_ANDROID_SDK:-${ANDROID_HOME:-}}
tools=${ROOMGUARD_ANDROID_TOOLS:-$sdk/build-tools/35.0.0}
android_jar="$sdk/platforms/android-35/android.jar"
release_repo=${ROOMGUARD_REPO:-kashrtx/roomguard}
[[ "$release_repo" =~ ^[a-zA-Z0-9_.-]+/[a-zA-Z0-9_.-]+$ ]] || {
    echo 'ROOMGUARD_REPO must be a GitHub owner/repository.' >&2
    exit 1
}
version=${ROOMGUARD_ANDROID_VERSION:-$(sed -n 's/^version = "\(.*\)"$/\1/p' "$repo/Cargo.toml" | head -n 1)}
version_code=${ROOMGUARD_ANDROID_VERSION_CODE:-$(python3 - "$version" <<'PY'
import re
import sys
major, minor, patch, beta = re.fullmatch(r'([0-9]+)\.([0-9]+)\.([0-9]+)(?:-beta\.([0-9]+))?', sys.argv[1]).groups()
print((int(major) * 10000 + int(minor) * 100 + int(patch)) * 100 + (int(beta) if beta else 99))
PY
)}
out="${1:-$repo/dist/roomguard-android.apk}"
[[ -n "$sdk" && -f "$android_jar" && -x "$tools/aapt2" ]] || {
    echo 'Install Android SDK platform 35 and build-tools 35.0.0.' >&2
    exit 1
}
mkdir -p "$(dirname "$out")"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/res/drawable" "$work/classes" "$work/dex" "$work/assets"
cat > "$work/ReleaseBuild.java" <<EOF
package org.roomguard.keypad;

final class ReleaseBuild {
    static final String REPOSITORY = "$release_repo";
    private ReleaseBuild() {}
}
EOF
if [[ -n "${ROOMGUARD_ANDROID_LIBS:-}" ]]; then
    cp -R "$ROOMGUARD_ANDROID_LIBS" "$work/lib"
else
    "$repo/android/build-native.sh" "$work/lib"
fi
cp "$repo"/android/keypad-art/* "$work/assets/"
cp "$repo"/assets/fonts/Inter-{Regular,SemiBold}.otf "$work/assets/"
cp "$repo"/assets/fonts/LICENSE-Inter.txt "$work/assets/"

cp -R "$repo/android/res/." "$work/res/"
cp "$repo/assets/icon/icon-256.png" "$work/res/drawable/roomguard.png"
"$tools/aapt2" compile --dir "$work/res" -o "$work/resources.zip"
"$tools/aapt2" link -I "$android_jar" --manifest "$repo/android/AndroidManifest.xml" \
    -A "$work/assets" --version-name "$version" --version-code "$version_code" \
    -o "$work/unaligned.apk" "$work/resources.zip"
mapfile -t java_files < <(find "$repo/android/src" -name '*.java' -type f | sort)
if command -v javac >/dev/null; then
    compiler=(javac)
else
    compiler=(java -m jdk.compiler/com.sun.tools.javac.Main)
fi
"${compiler[@]}" -encoding UTF-8 -source 8 -target 8 -classpath "$android_jar" -d "$work/classes" "$work/ReleaseBuild.java" "${java_files[@]}"
if command -v jar >/dev/null; then
    jar cf "$work/code.jar" -C "$work/classes" .
else
    java -m jdk.jartool/sun.tools.jar.Main cf "$work/code.jar" -C "$work/classes" .
fi
"$tools/d8" --min-api 23 --lib "$android_jar" --output "$work/dex" "$work/code.jar"
zip -q -j "$work/unaligned.apk" "$work/dex/classes.dex"
(cd "$work" && zip -q -0 -r unaligned.apk lib)
"$tools/zipalign" -P 16 -f 4 "$work/unaligned.apk" "$work/aligned.apk"
if [[ -n "${ROOMGUARD_ANDROID_KEYSTORE:-}" ]]; then
    : "${ROOMGUARD_ANDROID_PASS_FILE:?Set the absolute path to the signing password file.}"
    "$tools/apksigner" sign --ks "$ROOMGUARD_ANDROID_KEYSTORE" --ks-key-alias roomguard \
        --ks-pass "file:$ROOMGUARD_ANDROID_PASS_FILE" \
        --out "$out" "$work/aligned.apk"
    "$tools/apksigner" verify --min-sdk-version 23 "$out"
else
    cp "$work/aligned.apk" "$out"
fi
python3 "$repo/android/check-keypad-assets.py" "$out"
"$tools/aapt2" dump badging "$out" | sed -n '1,5p'
