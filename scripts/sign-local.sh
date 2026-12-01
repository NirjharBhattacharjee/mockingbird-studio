#!/bin/zsh
# Free local code signing for mockingbird-studio.app.
#
# macOS keeps a Screen Recording, Camera or Microphone grant for an app's
# designated requirement. An ad-hoc signature's requirement is the build's
# own hash, so every rebuild is a new app to macOS. A self-signed
# certificate's requirement is the bundle identifier plus the certificate,
# which stays the same from one build to the next.
#
#   sign-local.sh create   makes the certificate, once. Run it yourself.
#   sign-local.sh <app>    signs the app with the certificate if it exists,
#                          ad hoc if it doesn't. bundle.sh calls this.
#
# KEYCHAIN picks the keychain (default: the login keychain). Nothing is
# sent anywhere: no Apple account, no timestamp server.
set -euo pipefail
NAME="mockingbird studio local"
KEYCHAIN=${KEYCHAIN:-$HOME/Library/Keychains/login.keychain-db}

have() { security find-certificate -c "$NAME" "$KEYCHAIN" >/dev/null 2>&1 }

case ${1:-} in
create)
  if have; then
    echo "$NAME is already in $KEYCHAIN"
    exit 0
  fi
  TMP=$(mktemp -d)
  trap 'rm -rf "$TMP"' EXIT
  cat > "$TMP/cert.cnf" <<CNF
[req]
distinguished_name = dn
x509_extensions = ext
prompt = no
[dn]
CN = $NAME
[ext]
basicConstraints = critical, CA:false
keyUsage = critical, digitalSignature
extendedKeyUsage = critical, codeSigning
CNF
  # macOS's own LibreSSL writes a .p12 that `security import` reads.
  /usr/bin/openssl req -x509 -newkey rsa:2048 -nodes -days 3650 \
    -config "$TMP/cert.cnf" -keyout "$TMP/key.pem" -out "$TMP/cert.pem" 2>/dev/null
  PASS=$(/usr/bin/openssl rand -hex 16)
  /usr/bin/openssl pkcs12 -export -inkey "$TMP/key.pem" -in "$TMP/cert.pem" \
    -name "$NAME" -passout "pass:$PASS" -out "$TMP/id.p12"
  security import "$TMP/id.p12" -k "$KEYCHAIN" -P "$PASS" -T /usr/bin/codesign
  echo "made $NAME in $KEYCHAIN"
  ;;
"")
  echo "usage: sign-local.sh create | sign-local.sh <app>" >&2
  exit 2
  ;;
*)
  if have; then
    codesign --force --timestamp=none --keychain "$KEYCHAIN" --sign "$NAME" "$1"
  else
    codesign --force --sign - "$1"
  fi
  ;;
esac
