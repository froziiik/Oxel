#!/bin/sh
# Makes the two secrets of a release, once for all versions, in a new folder that only you can read:
# - certificate.p12: our own certificate for signing the Mac app. Gatekeeper doesn't know it, so every release still
#   keeps the same Designated Requirement, while self_update hands Keychain items to the new build's cdhash before swap.
# - update-key.pem: signs SHA256SUMS. Oxel only installs updates with that signature. Its public half is assets/update-key.pub.
# Usage: tools/make-signing-keys.sh FOLDER. With --upload FOLDER it puts them into the repository's secrets for CI.
# Keep a backup. Without them, installed copies can't update themselves any more.
set -eu
root="$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)"
if [ "${1:-}" = --upload ]; then
  cd "${2:?Which folder?}"
  base64 < certificate.p12 | gh secret set OXEL_CERTIFICATE --repo froziiik/Oxel
  gh secret set OXEL_CERTIFICATE_PASSWORD --repo froziiik/Oxel < certificate-password.txt
  gh secret set OXEL_UPDATE_KEY --repo froziiik/Oxel < update-key.pem
  exit
fi
folder=${1:?Where to? For example ~/Oxel-signing-keys}
case "$folder" in /*) ;; *) folder="$PWD/$folder" ;; esac
case "$folder/" in "$root"/*) echo "Not inside the repository." >&2; exit 1 ;; esac
# The Mac's own openssl knows no Ed25519.
openssl=openssl
for each in /opt/homebrew/opt/openssl@3/bin/openssl /usr/local/opt/openssl@3/bin/openssl; do [ ! -x "$each" ] || openssl=$each; done
"$openssl" version | grep -q '^OpenSSL 3' || { echo "This needs OpenSSL 3: brew install openssl@3" >&2; exit 1; }
umask 077
# Fails if it's there: never write over keys.
mkdir "$folder"
cd "$folder"
cat > certificate.cnf <<'CNF'
[req]
distinguished_name = name
x509_extensions = use
prompt = no
[name]
CN = Oxel
[use]
basicConstraints = critical, CA:false
keyUsage = critical, digitalSignature
extendedKeyUsage = critical, codeSigning
CNF
"$openssl" rand -hex 24 | tr -d '\n' > certificate-password.txt
# A signature without Apple's timestamp ends with its certificate, so this one lasts.
"$openssl" req -x509 -newkey rsa:3072 -nodes -days 9125 -config certificate.cnf -keyout certificate.key -out certificate.pem 2>/dev/null
# The Mac reads only the older kind of file.
"$openssl" pkcs12 -export -legacy -name Oxel -inkey certificate.key -in certificate.pem -out certificate.p12 -passout file:certificate-password.txt
"$openssl" genpkey -algorithm ed25519 -out update-key.pem
rm certificate.key certificate.cnf
"$openssl" pkey -in update-key.pem -pubout -outform DER | tail -c 32 | od -An -v -tx1 | tr -d ' \n' > "$root/assets/update-key.pub"
echo "Made $folder and assets/update-key.pub"
