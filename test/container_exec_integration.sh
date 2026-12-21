#!/usr/bin/env bash
set -euo pipefail

IMAGE="${1:-hako-fixture-exec:test}"
PLATFORM_FLAG=()
if [[ -n "${HAKO_DOCKER_PLATFORM:-}" ]]; then
  PLATFORM_FLAG=(--platform "${HAKO_DOCKER_PLATFORM}")
fi

CONTAINER_NAME="hako-exec-ci-test-$$"
TLS_PEER_NAME="hako-exec-tls-peer"
NETWORK_NAME="hako-exec-test-net-$$"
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
  -subj "/CN=hako-exec-test-ca" >/dev/null 2>&1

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

# Start controlled TLS peer using `hako run` on an isolated Docker DNS network.
docker run -d ${PLATFORM_FLAG[@]+"${PLATFORM_FLAG[@]}"} \
  --name "${TLS_PEER_NAME}-$$" \
  --network "${NETWORK_NAME}" \
  --network-alias "${TLS_PEER_NAME}" \
  --read-only \
  --tmpfs /tmp:rw,nosuid,nodev,mode=1777 \
  -v "${CERT_DIR}:/certs:ro" \
  "${IMAGE}" \
  run -- /app/bin/fixture-exec-server --tls-echo-server 4443 /certs/server.pem /certs/server.key >/dev/null

for _ in $(seq 1 40); do
  if docker logs "${TLS_PEER_NAME}-$$" 2>&1 | grep -q 'tls_echo_server listening on 4443'; then
    break
  fi
  sleep 0.1
done

echo "==> 1. Verify OCI metadata (non-root user, HAKO_CONFIG)"
user="$(docker inspect --format '{{.Config.User}}' "${IMAGE}")"
[[ "${user}" == "1001:1001" ]] || { echo "FAIL: expected User 1001:1001, got ${user}" >&2; exit 1; }

echo "==> 2. Verify /bin/sh does not exist and cannot be executed"
if docker run --rm ${PLATFORM_FLAG[@]+"${PLATFORM_FLAG[@]}"} --entrypoint /bin/sh "${IMAGE}" -c 'echo should-not-run' >/dev/null 2>&1; then
  echo "FAIL: /bin/sh executed inside shell-less exec image!" >&2
  exit 1
fi

echo "==> 3. Verify hako validate passes inside container"
docker run --rm ${PLATFORM_FLAG[@]+"${PLATFORM_FLAG[@]}"} "${IMAGE}" validate

echo "==> 4. Verify hako run exercises dlopen(libsodium), DNS, TLS, cacert, tzdata, and shell-less probe"
run_out="$(docker run --rm ${PLATFORM_FLAG[@]+"${PLATFORM_FLAG[@]}"} \
  --network "${NETWORK_NAME}" \
  --read-only \
  --tmpfs /tmp:rw,nosuid,nodev,mode=1777 \
  -v "${CERT_DIR}:/certs:ro" \
  -e FIXTURE_GREETING=from-hako-run \
  -e FIXTURE_TLS_HOST="${TLS_PEER_NAME}" \
  -e FIXTURE_TLS_PORT=4443 \
  -e FIXTURE_TLS_CA=/certs/ca.pem \
  "${IMAGE}" run -- /app/bin/fixture-exec-server --print-checks)"
echo "${run_out}"
grep -q '^greeting=from-hako-run$' <<< "${run_out}"
grep -q '^libsodium_loaded=true$' <<< "${run_out}"
grep -q '^libsodium_version=1\.' <<< "${run_out}"
grep -q '^cacerts_present=true$' <<< "${run_out}"
grep -q '^tzdata_present=true$' <<< "${run_out}"
grep -q '^nsswitch_present=true$' <<< "${run_out}"
grep -q '^dns_ok=true$' <<< "${run_out}"
grep -q '^tls_ok=true$' <<< "${run_out}"

probe_out="$(docker run --rm ${PLATFORM_FLAG[@]+"${PLATFORM_FLAG[@]}"} --read-only --tmpfs /tmp:rw,nosuid,nodev,mode=1777 \
  "${IMAGE}" run -- /app/bin/fixture-exec-server --shell-probe)"
echo "${probe_out}"
grep -q '^system_exit=127$' <<< "${probe_out}"
grep -q '^posix_spawn_exit=0$' <<< "${probe_out}"

echo "==> 5. Verify failing pre_start aborts boot with exit code 42"
set +e
docker run --rm ${PLATFORM_FLAG[@]+"${PLATFORM_FLAG[@]}"} --read-only --tmpfs /tmp:rw,nosuid,nodev,mode=1777 \
  -e FAIL_PRE_START=true "${IMAGE}"
fail_rc=$?
set -e
[[ "${fail_rc}" -eq 42 ]] || { echo "FAIL: expected exit code 42 from failing pre_start, got ${fail_rc}" >&2; exit 1; }

echo "==> 6. Start exec container with --read-only, --tmpfs /tmp, custom PORT, DNS+TLS peer"
docker run -d ${PLATFORM_FLAG[@]+"${PLATFORM_FLAG[@]}"} \
  --name "${CONTAINER_NAME}" \
  --network "${NETWORK_NAME}" \
  --read-only \
  --tmpfs /tmp:rw,nosuid,nodev,mode=1777 \
  -v "${CERT_DIR}:/certs:ro" \
  -e FIXTURE_GREETING=exec-ro-ok \
  -e FIXTURE_TLS_HOST="${TLS_PEER_NAME}" \
  -e FIXTURE_TLS_PORT=4443 \
  -e FIXTURE_TLS_CA=/certs/ca.pem \
  -e PORT=8090 \
  -p 127.0.0.1::8090 \
  "${IMAGE}" >/dev/null

echo "==> 7. Wait for built-in /bin/hako healthcheck (inherits hako.json + PORT env)"
healthy=0
for _ in $(seq 1 50); do
  if docker exec "${CONTAINER_NAME}" /bin/hako healthcheck; then
    healthy=1
    break
  fi
  sleep 0.1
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

echo "==> 9. Verify SIGHUP, SIGUSR1, SIGUSR2 reach primary without killing supervision"
docker kill --signal=SIGHUP "${CONTAINER_NAME}" >/dev/null
docker kill --signal=SIGUSR1 "${CONTAINER_NAME}" >/dev/null
docker kill --signal=SIGUSR2 "${CONTAINER_NAME}" >/dev/null
sleep 0.2

mapped_port="$(docker port "${CONTAINER_NAME}" 8090/tcp | head -n1 | awk -F: '{print $NF}')"
body="$(curl -fsS "http://127.0.0.1:${mapped_port}/health")"
echo "GET /health -> ${body}"
jq -e '
  .status == "ok"
  and .greeting == "exec-ro-ok"
  and .pre_start_marker == "pre_start_ok:exec-ro-ok"
  and .sighup_count >= 1
  and .sigusr1_count >= 1
  and .sigusr2_count >= 1
  and .libsodium_loaded == true
  and (.libsodium_version | startswith("1."))
  and .cacerts_present == true
  and .tzdata_present == true
  and .nsswitch_present == true
  and .dns_ok == true
  and .tls_ok == true
' <<< "${body}" >/dev/null

echo "==> 10. Verify SIGTERM triggers graceful exec shutdown with exit code 0"
docker kill --signal=SIGTERM "${CONTAINER_NAME}" >/dev/null
exit_code="$(docker wait "${CONTAINER_NAME}")"
logs="$(docker logs "${CONTAINER_NAME}" 2>&1 || true)"
echo "--- container logs ---"
echo "${logs}"
echo "----------------------"
[[ "${exit_code}" -eq 0 ]] || { echo "FAIL: expected graceful SIGTERM exit code 0, got ${exit_code}" >&2; exit 1; }
grep -q 'fixture_exec shutting down gracefully' <<< "${logs}"

echo "ALL EXEC CONTAINER INTEGRATION CHECKS PASSED (${IMAGE})"
