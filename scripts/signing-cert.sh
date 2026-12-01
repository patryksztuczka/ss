#!/bin/sh
# Creates ss's self-signed code signing identity: a 10-year RSA certificate
# with the codeSigning usage, its key and a .p12 for CI. Prints the
# certificate's SHA-1, which resources/update-requirement.txt pins: installed
# copies only accept updates signed with this key, so keep the folder backed up
# (a password manager). Losing it means every user reinstalls ss by hand.
#
#   scripts/signing-cert.sh ~/Documents/ss-signing
set -eu

if [ "$#" -ne 1 ]; then
  echo "usage: $0 OUT_DIR" >&2
  exit 2
fi
out=$1
if [ -e "$out/ss-signing.p12" ]; then
  echo "$out/ss-signing.p12 already exists; refusing to replace the signing key" >&2
  exit 1
fi
mkdir -p "$out"
chmod 700 "$out"
umask 077

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cat >"$work/openssl.cnf" <<'EOF'
[req]
distinguished_name = dn
prompt = no
x509_extensions = ext
[dn]
CN = ss Release Signing
[ext]
basicConstraints = critical, CA:false
keyUsage = critical, digitalSignature
extendedKeyUsage = critical, codeSigning
subjectKeyIdentifier = hash
EOF

password=$(openssl rand -hex 24)
openssl req -x509 -newkey rsa:3072 -nodes -days 3650 -config "$work/openssl.cnf" \
  -keyout "$out/ss-signing.key.pem" -out "$out/ss-signing.cert.pem" 2>/dev/null
# /usr/bin/openssl is LibreSSL, whose PKCS#12 defaults (3DES) `security import` reads.
openssl pkcs12 -export -name "ss Release Signing" \
  -inkey "$out/ss-signing.key.pem" -in "$out/ss-signing.cert.pem" \
  -out "$out/ss-signing.p12" -passout "pass:$password"
printf '%s\n' "$password" >"$out/ss-signing.p12.password"

sha1=$(openssl x509 -in "$out/ss-signing.cert.pem" -outform der | shasum -a 1 | cut -d' ' -f1)
printf '%s\n' "$sha1" >"$out/ss-signing.sha1"

echo "Wrote $out:"
ls -1 "$out"
echo
echo "Certificate SHA-1: $sha1"
echo "Pin it in resources/update-requirement.txt, then store the identity for CI:"
echo "  base64 -i $out/ss-signing.p12 | gh secret set SS_SIGNING_CERTIFICATE"
echo "  gh secret set SS_SIGNING_CERTIFICATE_PASSWORD < $out/ss-signing.p12.password"
