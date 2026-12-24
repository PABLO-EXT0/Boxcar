#!/usr/bin/env bash
# Runs the release's collecting, signing check and feed writing on made-up
# packages with a throwaway key. Publishes nothing.
set -euo pipefail

HERE=$(cd "$(dirname "$0")" && pwd)
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
export RELEASE_VERSION=1.2.3 REPO=owner/repo NOTES="- a note"

mkdir -p "$WORK/in/linux-artifacts" "$WORK/in/windows-artifacts" "$WORK/in/android-artifacts"
for f in linux-artifacts/Boxcar_1.2.3_amd64.AppImage linux-artifacts/Boxcar_1.2.3_amd64.deb \
  windows-artifacts/Boxcar_1.2.3_x64-setup.exe android-artifacts/Boxcar-1.2.3-android-arm64.apk; do
  echo "$f" >"$WORK/in/$f"
done
"$HERE/collect-release.sh" "$WORK/in" "$WORK/out"
(cd "$WORK/out" && sha256sum Boxcar-1.2.3-android-arm64.apk >Boxcar-1.2.3-android-arm64.apk.sha256)

npx --no-install tauri signer generate --ci -p "" -w "$WORK/key" >/dev/null
printf '{"plugins":{"updater":{"pubkey":"%s"}}}' "$(cat "$WORK/key.pub")" >"$WORK/conf.json"
FILES=("$WORK/out/Boxcar_1.2.3_amd64.AppImage" "$WORK/out/Boxcar_1.2.3_x64-setup.exe"
  "$WORK/out/Boxcar-1.2.3-android-arm64.apk")
for file in "${FILES[@]}"; do
  TAURI_SIGNING_PRIVATE_KEY="$(cat "$WORK/key")" TAURI_SIGNING_PRIVATE_KEY_PASSWORD="" \
    npx --no-install tauri signer sign --app-version "$RELEASE_VERSION" "$file" >/dev/null
done
node "$HERE/verify-signature.mjs" "$WORK/conf.json" "${FILES[@]}"
node "$HERE/make-feed.mjs" "$WORK/out" "$WORK/latest.json"
jq -e '.version == "1.2.3" and (.platforms | length) == 3
  and (.platforms["android-aarch64"].sha256 | length) == 64' "$WORK/latest.json" >/dev/null

echo tampered >>"${FILES[0]}"
if node "$HERE/verify-signature.mjs" "$WORK/conf.json" "${FILES[0]}" 2>/dev/null; then
  echo "A tampered file passed" >&2
  exit 1
fi
# The whole signing script, with made-up Android tools: apksigner reports the
# certificate in FAKE_CERT.
TOOLS="$WORK/sdk/build-tools/36.0.0"
mkdir -p "$TOOLS" "$WORK/repo/src-tauri"
cp "$WORK/conf.json" "$WORK/repo/src-tauri/tauri.conf.json"
ln -s "$HERE/../../node_modules" "$WORK/repo/node_modules"
cat >"$TOOLS/zipalign" <<'SH'
#!/usr/bin/env bash
cp "${@: -2:1}" "${@: -1}"
SH
cat >"$TOOLS/apksigner" <<'SH'
#!/usr/bin/env bash
case "$*" in
  sign*) out=; while [ $# -gt 1 ]; do [ "$1" = --out ] && out=$2; shift; done
    { cat "$1"; echo signed; } >"$out" ;;
  *--print-certs*) echo "Signer #1 certificate SHA-256 digest: $FAKE_CERT" ;;
esac
SH
cat >"$TOOLS/aapt2" <<'SH'
#!/usr/bin/env bash
echo "package: name='com.boxcar.app' versionCode='1' versionName='$RELEASE_VERSION'"
SH
chmod +x "$TOOLS"/*

sign_with_cert() {
  rm -rf "$WORK/sign"
  cp -r "$WORK/out" "$WORK/sign"
  rm -f "$WORK/sign"/*.sig
  (cd "$WORK/repo" && FAKE_CERT=$1 ANDROID_HOME="$WORK/sdk" GITHUB_STEP_SUMMARY= \
    TAURI_SIGNING_PRIVATE_KEY="$(cat "$WORK/key")" TAURI_SIGNING_PRIVATE_KEY_PASSWORD="" \
    ANDROID_KEYSTORE_BASE64=eA== ANDROID_KEYSTORE_PASSWORD=x ANDROID_KEY_ALIAS=x \
    ANDROID_KEY_PASSWORD=x "$HERE/sign-release.sh" "$WORK/sign")
}
sign_with_cert 56f725b5cc8966385fcaab6a627a7941656c42a3d57c03b292e4d2eff4866e7c >/dev/null
if sign_with_cert "$(printf '0%.0s' {1..64})" >/dev/null 2>"$WORK/refusal"; then
  echo "An APK with another certificate was signed" >&2
  exit 1
fi
grep -q "Refusing to sign: the APK certificate" "$WORK/refusal"
# Nothing was changed or signed.
cmp "$WORK/out/Boxcar-1.2.3-android-arm64.apk" "$WORK/sign/Boxcar-1.2.3-android-arm64.apk"
test -z "$(find "$WORK/sign" -name '*.sig')"
test "$(node "$HERE/next-version.mjs" 0.1.0 "")" = 0.1.0
test "$(node "$HERE/next-version.mjs" 0.1.0 0.1.4 refs/tags/boxcar-v0.1.5)" = 0.1.6
echo "Release scripts OK"
