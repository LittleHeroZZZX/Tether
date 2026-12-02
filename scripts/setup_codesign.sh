#!/usr/bin/env bash
set -euo pipefail

# Creates a persistent self-signed Code Signing identity ("Tether Local Signing")
# in the user's login keychain so macOS TCC (Accessibility & Apple Reminders)
# preserves permissions across Tether.app rebuilds and updates.

IDENTITY_NAME="${TETHER_CODESIGN_IDENTITY:-Tether Local Signing}"
LOGIN_KEYCHAIN="$HOME/Library/Keychains/login.keychain-db"

if security find-identity -p codesigning "$LOGIN_KEYCHAIN" 2>/dev/null | grep -Fq "\"$IDENTITY_NAME\""; then
  echo "Code signing identity '$IDENTITY_NAME' already exists in login keychain."
  security find-identity -p codesigning "$LOGIN_KEYCHAIN" | grep -F "\"$IDENTITY_NAME\""
  exit 0
fi

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

cat > "$TMP_DIR/cert.cfg" <<EOF
[ req ]
default_bits       = 2048
distinguished_name = dn
x509_extensions    = v3_codesign
prompt             = no

[ dn ]
CN = $IDENTITY_NAME
O  = Tether Local Dev

[ v3_codesign ]
basicConstraints       = critical, CA:FALSE
keyUsage               = critical, digitalSignature
extendedKeyUsage       = critical, codeSigning
subjectKeyIdentifier   = hash
EOF

echo "Generating 10-year local code signing certificate '$IDENTITY_NAME'..."
openssl req -x509 -newkey rsa:2048 -nodes \
  -keyout "$TMP_DIR/key.pem" \
  -out "$TMP_DIR/cert.pem" \
  -days 3650 \
  -config "$TMP_DIR/cert.cfg" 2>/dev/null

P12_PASS="tether-local-signing"
# Support both OpenSSL 3 (-legacy for macOS Security.framework PKCS12 compatibility) and LibreSSL
if openssl pkcs12 -help 2>&1 | grep -q -- "-legacy"; then
  openssl pkcs12 -export -legacy \
    -inkey "$TMP_DIR/key.pem" \
    -in "$TMP_DIR/cert.pem" \
    -out "$TMP_DIR/identity.p12" \
    -passout "pass:$P12_PASS" \
    -name "$IDENTITY_NAME"
else
  openssl pkcs12 -export \
    -inkey "$TMP_DIR/key.pem" \
    -in "$TMP_DIR/cert.pem" \
    -out "$TMP_DIR/identity.p12" \
    -passout "pass:$P12_PASS" \
    -name "$IDENTITY_NAME"
fi

echo "Importing '$IDENTITY_NAME' into $LOGIN_KEYCHAIN..."
security import "$TMP_DIR/identity.p12" \
  -k "$LOGIN_KEYCHAIN" \
  -P "$P12_PASS" \
  -T /usr/bin/codesign \
  -T /usr/bin/security

echo "Verifying imported identity..."
security find-identity -p codesigning "$LOGIN_KEYCHAIN" | grep -F "\"$IDENTITY_NAME\""
echo "Done. Future builds signed with '$IDENTITY_NAME' will keep a stable Designated Requirement."
