#!/bin/bash
# Run only on an ephemeral macOS release runner. Neither credentials nor
# the temporary keychain are part of the distribution.
set -euo pipefail
umask 077
kit=$1
app="$kit/Rescue.app"
cli="$kit/rescue"
credentials="${APPLE_CERTIFICATE_BASE64:-}${APPLE_CERTIFICATE_PASSWORD:-}${APPLE_API_KEY_BASE64:-}${APPLE_API_KEY_ID:-}${APPLE_API_ISSUER_ID:-}"
if [[ -z "$credentials" ]]; then
    codesign --force --sign - "$cli"
    codesign --force --sign - "$app"
    status=unnotarized
else
    : "${APPLE_CERTIFICATE_BASE64:?Missing certificate}" "${APPLE_CERTIFICATE_PASSWORD:?Missing password}"
    : "${APPLE_API_KEY_BASE64:?Missing key}" "${APPLE_API_KEY_ID:?Missing key ID}" "${APPLE_API_ISSUER_ID:?Missing issuer}"
    tmp=$(mktemp -d)
    keychain="$tmp/release.keychain-db"
    cleanup() {
        security delete-keychain "$keychain" >/dev/null 2>&1 || true
        rm -rf -- "$tmp"
    }
    trap cleanup EXIT
    password=$(openssl rand -hex 32)
    printf %s "$APPLE_CERTIFICATE_BASE64" | base64 -D > "$tmp/identity.p12"
    printf %s "$APPLE_API_KEY_BASE64" | base64 -D > "$tmp/AuthKey.p8"
    security create-keychain -p "$password" "$keychain"
    security set-keychain-settings -lut 21600 "$keychain"
    security unlock-keychain -p "$password" "$keychain"
    security import "$tmp/identity.p12" -k "$keychain" -P "$APPLE_CERTIFICATE_PASSWORD" -T /usr/bin/codesign
    security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$password" "$keychain" >/dev/null
    identity=$(security find-identity -v -p codesigning "$keychain" | awk '/Developer ID Application:/ {print $2; exit}')
    [[ "$identity" =~ ^[0-9A-Fa-f]{40}$ ]] || { echo "Missing Developer ID Application identity"; exit 1; }
    for target in "$cli" "$app"; do
        codesign --force --timestamp --options runtime --keychain "$keychain" --sign "$identity" "$target"
    done
    ditto -c -k --keepParent "$kit" "$tmp/notary.zip"
    xcrun notarytool submit "$tmp/notary.zip" --key "$tmp/AuthKey.p8" \
        --key-id "$APPLE_API_KEY_ID" --issuer "$APPLE_API_ISSUER_ID" \
        --wait --output-format json > "$tmp/result.json"
    python -c 'import json,sys; r=json.load(open(sys.argv[1])); print("Apple notarization",r["status"],r["id"]); sys.exit(r["status"] != "Accepted")' "$tmp/result.json"
    xcrun stapler staple "$app"
    xcrun stapler validate "$app"
    status=notarized
fi
for target in "$cli" "$app"; do
    codesign --verify --strict --verbose=2 "$target"
done
echo "status=$status" >> "$GITHUB_OUTPUT"
