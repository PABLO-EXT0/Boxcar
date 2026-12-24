#!/usr/bin/env bash
# Signs the three updater packages in one folder. Run only by the approved
# release job: it needs the signing secrets in the environment.
# Usage: RELEASE_VERSION=1.2.3 .github/scripts/sign-release.sh <folder>
set -euo pipefail

DIR=$1
for name in RELEASE_VERSION TAURI_SIGNING_PRIVATE_KEY ANDROID_KEYSTORE_BASE64 \
  ANDROID_KEYSTORE_PASSWORD ANDROID_KEY_ALIAS ANDROID_KEY_PASSWORD; do
  test -n "${!name:-}" || { echo "Missing $name" >&2; exit 1; }
done
# The signer reads the key and its password from the environment. An unset
# password would make it prompt, so an empty one is set explicitly.
export TAURI_SIGNING_PRIVATE_KEY_PASSWORD="${TAURI_SIGNING_PRIVATE_KEY_PASSWORD:-}"

APPIMAGE="$DIR/Boxcar_${RELEASE_VERSION}_amd64.AppImage"
EXE="$DIR/Boxcar_${RELEASE_VERSION}_x64-setup.exe"
APK="$DIR/Boxcar-${RELEASE_VERSION}-android-arm64.apk"
for file in "$APPIMAGE" "$EXE" "$APK"; do
  test -s "$file" || { echo "Refusing to sign: $file is missing" >&2; exit 1; }
done

# 1) Android: the APK gets the app's own signature first, since that changes it.
TOOLS="$ANDROID_HOME/build-tools/36.0.0"
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
(umask 077 && printf '%s' "$ANDROID_KEYSTORE_BASE64" | base64 --decode >"$WORK/release.jks")
"$TOOLS/zipalign" -f -p 4 "$APK" "$WORK/aligned.apk"
"$TOOLS/apksigner" sign \
  --ks "$WORK/release.jks" \
  --ks-key-alias "$ANDROID_KEY_ALIAS" \
  --ks-pass env:ANDROID_KEYSTORE_PASSWORD \
  --key-pass env:ANDROID_KEY_PASSWORD \
  --out "$WORK/signed.apk" \
  "$WORK/aligned.apk"
rm "$WORK/release.jks"
"$TOOLS/apksigner" verify "$WORK/signed.apk"
# Android only installs an update signed with the certificate already on the
# phone, so any other one is refused. This is the certificate of boxcar-v0.1.0.
PIN=56f725b5cc8966385fcaab6a627a7941656c42a3d57c03b292e4d2eff4866e7c
CERT=$("$TOOLS/apksigner" verify --print-certs "$WORK/signed.apk" | grep -F "certificate SHA-256 digest:")
echo "$CERT"
if [ "$(sed 's/.*digest: *//' <<<"$CERT" | sort -u)" != "$PIN" ]; then
  echo "Refusing to sign: the APK certificate is not the pinned $PIN" >&2
  exit 1
fi
mv "$WORK/signed.apk" "$APK"
if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
  printf 'APK signing certificate:\n\n    %s\n' "$CERT" >>"$GITHUB_STEP_SUMMARY"
fi
"$TOOLS/aapt2" dump badging "$APK" >"$WORK/badging.txt"
grep -F "package: name='com.boxcar.app' " "$WORK/badging.txt"
grep -F "versionName='$RELEASE_VERSION'" "$WORK/badging.txt"
(cd "$DIR" && sha256sum "$(basename "$APK")" >"$(basename "$APK").sha256")

# 2) Updater signatures (Ed25519). The CLI is the one locked in package-lock.json.
for file in "$APPIMAGE" "$EXE" "$APK"; do
  rm -f "$file.sig"
  npx --no-install tauri signer sign --app-version "$RELEASE_VERSION" "$file"
  test -s "$file.sig"
done
node "$(dirname "$0")/verify-signature.mjs" src-tauri/tauri.conf.json "$APPIMAGE" "$EXE" "$APK"
