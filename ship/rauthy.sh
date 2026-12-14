#!/usr/bin/env bash
set -euo pipefail

# ANSI color codes
RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
BLUE='\033[0;34m'
BOLD='\033[1m'
NC='\033[0m' # No Color

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$SCRIPT_DIR"

GREENSTREET_HOST="${1:-greenstreet@greenstreet.local}"
REMOTE_USER="${GREENSTREET_HOST%@*}"
REMOTE_DIR="/home/${REMOTE_USER}/app"
TIMESTAMP="$(date -u +%Y%m%dT%H%M%SZ)"

RAUTHY_IMAGE=$(awk '/^[[:space:]]*rauthy:/{in_r=1} in_r && /^[[:space:]]*image:/{print $2; exit}' docker-compose.rust.yaml)

echo -e "${BLUE}${BOLD}==> [1/6] Syncing docker-compose.rust.yaml (${RAUTHY_IMAGE}) to ${GREENSTREET_HOST}...${NC}"
scp docker-compose.rust.yaml "${GREENSTREET_HOST}:${REMOTE_DIR}/"

echo -e "${BLUE}${BOLD}==> [2/6] Pulling ${RAUTHY_IMAGE} (and alpine:3 for backup) on ${GREENSTREET_HOST} before stopping live instance...${NC}"
ssh "$GREENSTREET_HOST" "cd ${REMOTE_DIR} && docker compose -f docker-compose.rust.yaml pull rauthy && docker pull alpine:3"

echo -e "${BLUE}${BOLD}==> [3/6] Validating remote Rauthy config against ${RAUTHY_IMAGE}...${NC}"
ssh "$GREENSTREET_HOST" "cd ${REMOTE_DIR} && docker compose -f docker-compose.rust.yaml run --rm --no-deps rauthy validate-config -p /app/rauthy.cfg"

echo -e "${BLUE}${BOLD}==> [4/6] Cold-stopping live Rauthy and backing up Hiqlite data dir...${NC}"
ssh "$GREENSTREET_HOST" "cd ${REMOTE_DIR} && \
    mkdir -p ${REMOTE_DIR}/backups && \
    docker compose -f docker-compose.rust.yaml stop rauthy && \
    docker run --rm \
        -v ${REMOTE_DIR}/modules/rauthy/data:/data:ro \
        -v ${REMOTE_DIR}/backups:/backups \
        alpine:3 tar czf /backups/rauthy-data-${TIMESTAMP}.tar.gz -C /data . && \
    ls -lh ${REMOTE_DIR}/backups/rauthy-data-${TIMESTAMP}.tar.gz"

echo -e "${BLUE}${BOLD}==> [5/6] Starting upgraded Rauthy (${RAUTHY_IMAGE}) on ${GREENSTREET_HOST}...${NC}"
ssh "$GREENSTREET_HOST" "cd ${REMOTE_DIR} && docker compose -f docker-compose.rust.yaml up -d --no-deps --force-recreate rauthy"

echo -e "${BLUE}${BOLD}==> [6/6] Verifying Rauthy OIDC health on port 8085...${NC}"
RAUTHY_HEALTHY=false
for _ in $(seq 1 20); do
    if ssh "$GREENSTREET_HOST" "curl -sf http://127.0.0.1:8085/auth/v1/ping >/dev/null && curl -sf http://127.0.0.1:8085/auth/v1/.well-known/openid-configuration >/dev/null"; then
        RAUTHY_HEALTHY=true
        break
    fi
    sleep 1
done

if [ "$RAUTHY_HEALTHY" != true ]; then
    echo -e "${RED}${BOLD}ERROR: Rauthy failed health check on port 8085! Container logs:${NC}" >&2
    ssh "$GREENSTREET_HOST" "cd ${REMOTE_DIR} && docker compose -f docker-compose.rust.yaml logs --tail 50 rauthy" || true
    echo -e "${YELLOW}Pre-upgrade backup preserved at ${REMOTE_DIR}/backups/rauthy-data-${TIMESTAMP}.tar.gz${NC}" >&2
    exit 1
fi

sleep 2
echo -e "${BLUE}Recent Rauthy startup logs:${NC}"
ssh "$GREENSTREET_HOST" "cd ${REMOTE_DIR} && docker compose -f docker-compose.rust.yaml logs --tail 25 rauthy" || true

echo -e "${GREEN}${BOLD}🎉 Rauthy (${RAUTHY_IMAGE}) deployment to ${GREENSTREET_HOST} completed successfully!${NC}"
echo -e "${YELLOW}Pre-upgrade data backup: ${REMOTE_DIR}/backups/rauthy-data-${TIMESTAMP}.tar.gz${NC}"
