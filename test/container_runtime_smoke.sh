#!/usr/bin/env bash
# Smoke test for an exec runtime documented as supported (Bun, headless JVM):
# the image has no /bin/sh, boots read-only through /bin/hako, passes
# /bin/hako healthcheck, and stops gracefully on SIGTERM.
set -euo pipefail

IMAGE="${1:?usage: container_runtime_smoke.sh IMAGE}"
CONTAINER_NAME="hako-runtime-smoke-$$"

cleanup() {
  docker rm -f "${CONTAINER_NAME}" >/dev/null 2>&1 || true
}
trap cleanup EXIT

echo "==> ${IMAGE}: verify /bin/sh does not exist and cannot be executed"
if docker run --rm --entrypoint /bin/sh "${IMAGE}" -c 'echo should-not-run' >/dev/null 2>&1; then
  echo "FAIL: /bin/sh executed inside shell-less image ${IMAGE}" >&2
  exit 1
fi

echo "==> ${IMAGE}: start with --read-only rootfs and --tmpfs /tmp"
docker run -d \
  --name "${CONTAINER_NAME}" \
  --read-only \
  --tmpfs /tmp:rw,nosuid,nodev,mode=1777 \
  "${IMAGE}" >/dev/null

echo "==> ${IMAGE}: wait for /bin/hako healthcheck (hako.json defaults)"
healthy=0
for _ in $(seq 1 150); do
  if docker exec "${CONTAINER_NAME}" /bin/hako healthcheck >/dev/null 2>&1; then
    healthy=1
    break
  fi
  sleep 0.2
done
if [[ "${healthy}" -ne 1 ]]; then
  echo "FAIL: /bin/hako healthcheck never succeeded for ${IMAGE}" >&2
  docker logs "${CONTAINER_NAME}" >&2 || true
  exit 1
fi

echo "==> ${IMAGE}: verify SIGTERM stops the runtime gracefully"
docker kill --signal=SIGTERM "${CONTAINER_NAME}" >/dev/null
exit_code="$(timeout 30 docker wait "${CONTAINER_NAME}")" || {
  echo "FAIL: ${IMAGE} did not stop within 30s of SIGTERM" >&2
  docker logs "${CONTAINER_NAME}" >&2 || true
  exit 1
}
# Bun exits 0 from its handler; the JVM exits 143 (128 + SIGTERM) after its
# shutdown hooks run. Either is a graceful stop propagated through hako.
if [[ "${exit_code}" -ne 0 && "${exit_code}" -ne 143 ]]; then
  echo "FAIL: expected graceful exit code 0 or 143 for ${IMAGE}, got ${exit_code}" >&2
  docker logs "${CONTAINER_NAME}" >&2 || true
  exit 1
fi

echo "PASS: ${IMAGE}"
