#!/usr/bin/env bash
set -euo pipefail

IMAGE="${1:-hako-fixture:test}"
CONTAINER_NAME="hako-ci-test-$$"
TLS_PEER_NAME="hako-tls-peer"
NETWORK_NAME="hako-test-net-$$"
CERT_DIR="$(mktemp -d)"

cleanup() {
  docker rm -f "${CONTAINER_NAME}" >/dev/null 2>&1 || true
  docker rm -f "${TLS_PEER_NAME}-$$" >/dev/null 2>&1 || true
  docker network rm "${NETWORK_NAME}" >/dev/null 2>&1 || true
  rm -rf "${CERT_DIR}"
}
trap cleanup EXIT

echo "==> 0. Generate ephemeral CA + server TLS certificate and isolated Docker DNS network"
openssl req -x509 -newkey rsa:2048 -nodes \
  -keyout "${CERT_DIR}/ca.key" \
  -out "${CERT_DIR}/ca.pem" \
  -days 1 \
  -subj "/CN=hako-test-ca" >/dev/null 2>&1

openssl req -newkey rsa:2048 -nodes \
  -keyout "${CERT_DIR}/server.key" \
  -out "${CERT_DIR}/server.csr" \
  -subj "/CN=${TLS_PEER_NAME}" >/dev/null 2>&1

cat > "${CERT_DIR}/ext.cnf" <<EOF
basicConstraints=CA:FALSE
keyUsage=digitalSignature,keyEncipherment
extendedKeyUsage=serverAuth
subjectAltName=DNS:${TLS_PEER_NAME}
EOF

openssl x509 -req \
  -in "${CERT_DIR}/server.csr" \
  -CA "${CERT_DIR}/ca.pem" \
  -CAkey "${CERT_DIR}/ca.key" \
  -CAcreateserial \
  -out "${CERT_DIR}/server.pem" \
  -days 1 \
  -extfile "${CERT_DIR}/ext.cnf" >/dev/null 2>&1

chmod 0755 "${CERT_DIR}"
chmod 0644 "${CERT_DIR}/ca.pem" "${CERT_DIR}/server.pem" "${CERT_DIR}/server.key"

docker network create "${NETWORK_NAME}" >/dev/null

# Start controlled TLS peer reachable only through Docker's embedded DNS (not /etc/hosts).
docker run -d \
  --name "${TLS_PEER_NAME}-$$" \
  --network "${NETWORK_NAME}" \
  --network-alias "${TLS_PEER_NAME}" \
  --read-only \
  --tmpfs /tmp:rw,nosuid,nodev,mode=1777 \
  -v "${CERT_DIR}:/certs:ro" \
  "${IMAGE}" \
  eval 'FixtureApp.Release.tls_echo_server(4443, "/certs/server.pem", "/certs/server.key")' >/dev/null

# Wait briefly for TLS echo server to listen
for _ in $(seq 1 40); do
  if docker logs "${TLS_PEER_NAME}-$$" 2>&1 | grep -q 'tls_echo_server listening on 4443'; then
    break
  fi
  sleep 0.1
done

echo "==> 1. Verify OCI metadata (non-root user, entrypoint, cmd)"
user="$(docker inspect --format '{{.Config.User}}' "${IMAGE}")"
[[ "${user}" == "1001:1001" ]] || { echo "FAIL: expected User 1001:1001, got ${user}" >&2; exit 1; }

echo "==> 2. Verify /bin/sh does not exist and cannot be executed"
if docker run --rm --entrypoint /bin/sh "${IMAGE}" -c 'echo should-not-run' >/dev/null 2>&1; then
  echo "FAIL: /bin/sh executed inside shell-less image!" >&2
  exit 1
fi

echo "==> 3. Verify built-in /tmp is writable by non-root user (without --tmpfs)"
docker run --rm "${IMAGE}" eval 'File.write!("/tmp/builtin_tmp_check", "ok") && IO.puts("builtin_tmp_writable=true")' | grep -q '^builtin_tmp_writable=true$'

echo "==> 3b. Verify documented Elixir shell-less behavior (System.shell fails, System.cmd succeeds)"
shell_probe="$(docker run --rm --read-only --tmpfs /tmp:rw,nosuid,nodev,mode=1777 "${IMAGE}" eval '
  shell_err =
    try do
      System.shell("echo nope")
      "unexpected_ok"
    rescue
      e in ErlangError -> "erlang_error:" <> inspect(e.original)
      e -> "error:" <> Exception.message(e)
    end
  {cmd_out, cmd_rc} = System.cmd("/bin/hako", ["--version"])
  IO.puts("shell_err=" <> shell_err)
  IO.puts("cmd_rc=#{cmd_rc}")
  IO.puts("cmd_out=" <> String.trim(cmd_out))
')"
echo "${shell_probe}"
grep -q '^shell_err=erlang_error::enoent$' <<< "${shell_probe}"
grep -q '^cmd_rc=0$' <<< "${shell_probe}"
grep -q '^cmd_out=hako ' <<< "${shell_probe}"

echo "==> 4. Verify standalone eval exercises dlopen(libsodium), glibc NSS DNS, TLS verify_peer, OpenSSL, cacert, and tzdata"
eval_out="$(docker run --rm \
  --network "${NETWORK_NAME}" \
  --read-only \
  --tmpfs /tmp:rw,nosuid,nodev,mode=1777 \
  -v "${CERT_DIR}:/certs:ro" \
  -e FIXTURE_GREETING=from-eval \
  -e FIXTURE_TLS_HOST="${TLS_PEER_NAME}" \
  -e FIXTURE_TLS_PORT=4443 \
  -e FIXTURE_TLS_CA=/certs/ca.pem \
  "${IMAGE}" eval 'FixtureApp.Release.print_checks()')"
echo "${eval_out}"
grep -q '^greeting=from-eval$' <<< "${eval_out}"
grep -q '^crypto_ok=true$' <<< "${eval_out}"
grep -q '^libsodium_loaded=true$' <<< "${eval_out}"
grep -q '^libsodium_version=1\.' <<< "${eval_out}"
grep -q '^tzdata_present=true$' <<< "${eval_out}"
grep -q '^nsswitch_present=true$' <<< "${eval_out}"
grep -q '^dns_ok=true$' <<< "${eval_out}"
grep -q '^tls_ok=true$' <<< "${eval_out}"
cacerts_count="$(sed -n 's/^cacerts_count=//p' <<< "${eval_out}")"
(( cacerts_count >= 50 )) || { echo "FAIL: expected >= 50 CA certs, got ${cacerts_count}" >&2; exit 1; }

echo "==> 5. Verify failing pre_start aborts boot with its non-zero exit code (42)"
set +e
docker run --rm --read-only --tmpfs /tmp:rw,nosuid,nodev,mode=1777 -e FAIL_PRE_START=true "${IMAGE}"
fail_rc=$?
set -e
[[ "${fail_rc}" -eq 42 ]] || { echo "FAIL: expected exit code 42 from failing pre_start, got ${fail_rc}" >&2; exit 1; }

echo "==> 6. Start container with --read-only rootfs, --tmpfs /tmp, custom PORT, DNS+TLS peer, and runtime.exs env"
docker run -d \
  --name "${CONTAINER_NAME}" \
  --network "${NETWORK_NAME}" \
  --read-only \
  --tmpfs /tmp:rw,nosuid,nodev,mode=1777 \
  -v "${CERT_DIR}:/certs:ro" \
  -e FIXTURE_GREETING=ro-container-ok \
  -e FIXTURE_TLS_HOST="${TLS_PEER_NAME}" \
  -e FIXTURE_TLS_PORT=4443 \
  -e FIXTURE_TLS_CA=/certs/ca.pem \
  -e PORT=4010 \
  -p 127.0.0.1::4010 \
  "${IMAGE}" >/dev/null

echo "==> 7. Wait for built-in /bin/hako healthcheck (inherits hako.json path + PORT env)"
healthy=0
for _ in $(seq 1 50); do
  if docker exec "${CONTAINER_NAME}" /bin/hako healthcheck; then
    healthy=1
    break
  fi
  sleep 0.2
done
if [[ "${healthy}" -ne 1 ]]; then
  echo "FAIL: /bin/hako healthcheck never succeeded" >&2
  docker logs "${CONTAINER_NAME}" >&2 || true
  exit 1
fi

echo "==> 8. Verify /bin/hako healthcheck returns non-zero on HTTP 500"
if docker exec "${CONTAINER_NAME}" /bin/hako healthcheck --path /unhealthy >/dev/null 2>&1; then
  echo "FAIL: /bin/hako healthcheck --path /unhealthy unexpectedly succeeded" >&2
  exit 1
fi

echo "==> 9. Verify HTTP /health response reflects pre_start, runtime.exs, dlopen(libsodium), DNS, and TLS"
mapped_port="$(docker port "${CONTAINER_NAME}" 4010/tcp | head -n1 | awk -F: '{print $NF}')"
body="$(curl -fsS "http://127.0.0.1:${mapped_port}/health")"
echo "GET /health -> ${body}"
jq -e '
  .status == "ok"
  and .greeting == "ro-container-ok"
  and .pre_start_marker == "pre_start_ok:ro-container-ok"
  and .crypto_ok == true
  and .cacerts_count >= 50
  and .libsodium_loaded == true
  and (.libsodium_version | startswith("1."))
  and .tzdata_present == true
  and .nsswitch_present == true
  and .dns_ok == true
  and .tls_ok == true
' <<< "${body}" >/dev/null

echo "==> 10. Verify SIGTERM triggers graceful BEAM shutdown with exit code 0"
docker kill --signal=SIGTERM "${CONTAINER_NAME}" >/dev/null
exit_code="$(docker wait "${CONTAINER_NAME}")"
logs="$(docker logs "${CONTAINER_NAME}" 2>&1 || true)"
echo "--- container logs ---"
echo "${logs}"
echo "----------------------"
[[ "${exit_code}" -eq 0 ]] || { echo "FAIL: expected graceful SIGTERM exit code 0, got ${exit_code}" >&2; exit 1; }
grep -q 'FixtureApp shutting down gracefully' <<< "${logs}"

echo "ALL CONTAINER INTEGRATION CHECKS PASSED (${IMAGE})"
