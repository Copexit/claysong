#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Makes the throwaway test CA and server certificate that tests/engine.rs reads (ca.pem, server.pem, server.key).
# The public source ships no private key, so run this once before `cargo test -p net-broker`.
set -eu
cd "$(dirname "$0")"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
openssl req -x509 -new -nodes -newkey ec -pkeyopt ec_paramgen_curve:P-256 -keyout "$tmp/ca.key" -out ca.pem \
  -days 36500 -subj "/CN=net-broker test CA" \
  -addext "basicConstraints=critical,CA:TRUE" -addext "keyUsage=critical,keyCertSign"
openssl req -new -nodes -newkey ec -pkeyopt ec_paramgen_curve:P-256 -keyout "$tmp/server.key" -out "$tmp/server.csr" \
  -subj "/CN=localhost"
printf '%s\n' "basicConstraints=CA:FALSE" "extendedKeyUsage=serverAuth" \
  "subjectAltName=DNS:localhost,DNS:a.test,DNS:b.test,DNS:c.test,DNS:rebind.test,IP:127.0.0.1,IP:::1" > "$tmp/ext"
openssl x509 -req -in "$tmp/server.csr" -CA ca.pem -CAkey "$tmp/ca.key" -CAcreateserial -CAserial "$tmp/ca.srl" -out server.pem \
  -days 36500 -extfile "$tmp/ext"
openssl pkcs8 -topk8 -nocrypt -in "$tmp/server.key" -out server.key
echo "test certificates written to $(pwd)"
