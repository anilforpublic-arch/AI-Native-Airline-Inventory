#!/usr/bin/env bash
# AI Native Airline Inventory - Run, Seed, Verify, and Shutdown Script
# Usage: ./run.sh [start|stop|restart|status|build|verify|seed|down|db:start|db:stop|db:restart|logs [service]]
#
# Stack (decision log):
#   - PostgreSQL -> TimescaleDB image (Q6; partitioning deferred per Q7)  :5433
#   - Redis 7 (Q5)                                                        :6379
#   - NATS (DD-04)                                                        :4222 (monitor :8222)
#   - Services (DD-06): inventory :8080, product :8081, rules :8082,
#                       offer :8083, order :8084   (gateway :8090 lands with N9/N10)
#
# Q1=A build-run-test loop:
#   ./run.sh verify   -> writes REAL cargo build/test output to
#                        analysis/build_output.txt and analysis/test_output.txt

set -euo pipefail

# Configuration
PROJECT_ROOT="/Users/anilsharma/IT_Projects/AI Native Airline Inventory"
LOG_DIR="${PROJECT_ROOT}/logs"
PID_DIR="${PROJECT_ROOT}/.pids"
ANALYSIS_DIR="${PROJECT_ROOT}/analysis"

# Infrastructure containers
DB_CONTAINER_NAME="airline-pg16"
DB_IMAGE="timescale/timescaledb:latest-pg16"
DB_PORT=5433
DB_NAME="airline_inventory"
DB_USER="postgres"
DB_PASSWORD="postgres"
DATABASE_URL="postgres://${DB_USER}:${DB_PASSWORD}@localhost:${DB_PORT}/${DB_NAME}"

REDIS_CONTAINER_NAME="airline-redis"
REDIS_IMAGE="redis:7-alpine"
REDIS_PORT=6379

NATS_CONTAINER_NAME="airline-nats"
NATS_IMAGE="nats:2.10-alpine"
NATS_PORT=4222
NATS_MONITOR_PORT=8222

# Services: name:port (DD-06)
SERVICES=("inventory-service:8080" "product-service:8081" "rules-service:8082" "offer-service:8083" "order-service:8084")

# Colors for output
RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
BLUE='\033[0;34m'
NC='\033[0m' # No Color

log_info() {
    echo -e "${BLUE}[INFO]${NC} $1"
}

log_success() {
    echo -e "${GREEN}[SUCCESS]${NC} $1"
}

log_warn() {
    echo -e "${YELLOW}[WARN]${NC} $1"
}

log_error() {
    echo -e "${RED}[ERROR]${NC} $1"
}

# Check if docker is running
check_docker() {
    if ! docker info >/dev/null 2>&1; then
        log_error "Docker is not running. Please start Docker first."
        exit 1
    fi
}

# Ensure a container exists with the expected image.
# If an existing container runs a different image (e.g. the old postgres:16-alpine
# before the Q6 switch to TimescaleDB), it is recreated. Dev data is disposable:
# migrations are idempotent and inventory-service re-seeds demo flights on connect.
ensure_container() {
    local name="$1"
    local image="$2"
    shift 2
    if docker ps -q -f name="${name}" | grep -q .; then
        local current_image
        current_image=$(docker inspect -f '{{.Config.Image}}' "${name}")
        if [ "${current_image}" != "${image}" ]; then
            log_warn "Container ${name} runs ${current_image}, expected ${image} - recreating (dev data will be lost)"
            docker rm -f "${name}" >/dev/null
        else
            log_warn "Container ${name} is already running"
            return 0
        fi
    fi
    if docker ps -aq -f name="${name}" | grep -q .; then
        log_info "Starting existing container ${name}..."
        docker start "${name}" >/dev/null
    else
        log_info "Creating container ${name} (${image})..."
        # shellcheck disable=SC2086
        docker run -d --name "${name}" "$@" "${image}" >/dev/null
    fi
}

# Wait for a generic readiness predicate: wait_ready <desc> <max_attempts> <cmd...>
wait_ready() {
    local desc="$1"
    local max_attempts="$2"
    shift 2
    local attempt=0
    while [ $attempt -lt $max_attempts ]; do
        if "$@" >/dev/null 2>&1; then
            log_success "${desc} is ready!"
            return 0
        fi
        sleep 1
        attempt=$((attempt + 1))
    done
    log_error "${desc} failed to become ready within ${max_attempts} seconds"
    return 1
}

db_ready() {
    docker exec "${DB_CONTAINER_NAME}" pg_isready -U "${DB_USER}" -q
}

redis_ready() {
    [ "$(docker exec "${REDIS_CONTAINER_NAME}" redis-cli ping 2>/dev/null)" = "PONG" ]
}

nats_ready() {
    curl -sf "http://localhost:${NATS_MONITOR_PORT}/healthz"
}

http_ready() {
    curl -sf "http://localhost:$2/healthz"
}

# Start infrastructure containers (TimescaleDB, Redis, NATS)
start_infra() {
    check_docker
    ensure_container "${DB_CONTAINER_NAME}" "${DB_IMAGE}" \
        -e POSTGRES_PASSWORD="${DB_PASSWORD}" \
        -e POSTGRES_DB="${DB_NAME}" \
        -e POSTGRES_USER="${DB_USER}" \
        -p "${DB_PORT}:5432"
    wait_ready "Database (${DB_IMAGE})" 60 db_ready

    ensure_container "${REDIS_CONTAINER_NAME}" "${REDIS_IMAGE}" \
        -p "${REDIS_PORT}:6379"
    wait_ready "Redis" 30 redis_ready

    ensure_container "${NATS_CONTAINER_NAME}" "${NATS_IMAGE}" \
        -p "${NATS_PORT}:4222" \
        -p "${NATS_MONITOR_PORT}:8222"
    wait_ready "NATS" 30 nats_ready
}

# Stop infrastructure containers
stop_infra() {
    check_docker
    for name in "${DB_CONTAINER_NAME}" "${REDIS_CONTAINER_NAME}" "${NATS_CONTAINER_NAME}"; do
        if docker ps -q -f name="${name}" | grep -q .; then
            docker stop "${name}" >/dev/null
            log_success "Container ${name} stopped"
        else
            log_warn "Container ${name} not running"
        fi
    done
}

# Build the whole workspace
build_workspace() {
    log_info "Building workspace (cargo build --workspace)..."
    cd "${PROJECT_ROOT}"
    cargo build --workspace
    log_success "Workspace build complete"
}

# Start one service: start_one <name> <port>
start_one() {
    local name="$1"
    local port="$2"
    local binary="${PROJECT_ROOT}/target/debug/${name}"
    local pid_file="${PID_DIR}/${name}.pid"
    local log_file="${LOG_DIR}/${name}.log"

    if [ ! -x "${binary}" ]; then
        log_error "Binary not found: ${binary} - run './run.sh build' first"
        exit 1
    fi

    if [ -f "${pid_file}" ] && kill -0 "$(cat "${pid_file}")" 2>/dev/null; then
        log_warn "${name} is already running (PID: $(cat "${pid_file}"))"
        return 0
    fi

    log_info "Starting ${name} on 0.0.0.0:${port}..."
    DATABASE_URL="${DATABASE_URL}" \
    BIND_ADDR="0.0.0.0:${port}" \
    RUST_LOG="${RUST_LOG:-info,sqlx=warn}" \
    nohup "${binary}" >> "${log_file}" 2>&1 &

    local pid=$!
    echo $pid > "${pid_file}"
    log_info "${name} started with PID: ${pid} (logs: ${log_file})"

    if ! wait_ready "${name}" 20 http_ready "${name}" "${port}"; then
        log_error "${name} failed to respond on /healthz - last log lines:"
        tail -20 "${log_file}" || true
        stop_one "${name}"
        exit 1
    fi
}

# Stop one service: stop_one <name>
stop_one() {
    local name="$1"
    local pid_file="${PID_DIR}/${name}.pid"
    if [ -f "${pid_file}" ]; then
        local pid
        pid=$(cat "${pid_file}")
        if kill -0 "${pid}" 2>/dev/null; then
            kill "${pid}" 2>/dev/null || true
            local count=0
            while kill -0 "${pid}" 2>/dev/null && [ $count -lt 10 ]; do
                sleep 1
                count=$((count + 1))
            done
            if kill -0 "${pid}" 2>/dev/null; then
                log_warn "Force killing ${name} (PID: ${pid})"
                kill -9 "${pid}" 2>/dev/null || true
            fi
            log_success "${name} stopped (PID: ${pid})"
        else
            log_warn "${name} not running (stale PID: ${pid})"
        fi
        rm -f "${pid_file}"
    else
        log_warn "${name}: PID file not found"
    fi
}

start_services() {
    start_infra

    # Build if any service binary is missing
    local missing=0
    for entry in "${SERVICES[@]}"; do
        local name="${entry%%:*}"
        [ -x "${PROJECT_ROOT}/target/debug/${name}" ] || missing=1
    done
    if [ $missing -eq 1 ]; then
        build_workspace
    fi

    mkdir -p "${LOG_DIR}" "${PID_DIR}"
    for entry in "${SERVICES[@]}"; do
        start_one "${entry%%:*}" "${entry##*:}"
    done
    log_success "All services started"
}

stop_services() {
    for entry in "${SERVICES[@]}"; do
        stop_one "${entry%%:*}"
    done
}

status() {
    echo "=== AI Native Airline Inventory Status ==="
    echo ""

    # Infrastructure
    for spec in "Database:${DB_CONTAINER_NAME}:${DB_PORT}" "Redis:${REDIS_CONTAINER_NAME}:${REDIS_PORT}" "NATS:${NATS_CONTAINER_NAME}:${NATS_PORT}"; do
        local label="${spec%%:*}"
        local rest="${spec#*:}"
        local cname="${rest%%:*}"
        local cport="${rest##*:}"
        if docker ps -q -f name="${cname}" | grep -q .; then
            echo -e "${label}: ${GREEN}RUNNING${NC} (${cname} on port ${cport})"
        else
            echo -e "${label}: ${RED}STOPPED${NC}"
        fi
    done

    echo ""
    # Services
    for entry in "${SERVICES[@]}"; do
        local name="${entry%%:*}"
        local port="${entry##*:}"
        local pid_file="${PID_DIR}/${name}.pid"
        if [ -f "${pid_file}" ] && kill -0 "$(cat "${pid_file}")" 2>/dev/null; then
            echo -e "${name}: ${GREEN}RUNNING${NC} (PID: $(cat "${pid_file}"), port ${port}, log: logs/${name}.log)"
        else
            echo -e "${name}: ${RED}STOPPED${NC}"
        fi
    done

    echo ""
    echo "Logs: logs/<service>.log   (./run.sh logs [service])"
}

# Q1=A loop: real build + test output captured into analysis/ for review
verify() {
    cd "${PROJECT_ROOT}"
    mkdir -p "${ANALYSIS_DIR}"

    log_info "cargo build --workspace  ->  analysis/build_output.txt"
    set +e
    cargo build --workspace 2>&1 | tee "${ANALYSIS_DIR}/build_output.txt" | tail -30
    local build_status=${PIPESTATUS[0]}
    set -e

    if [ $build_status -ne 0 ]; then
        log_error "Build FAILED (exit ${build_status}) - see analysis/build_output.txt"
        return $build_status
    fi
    log_success "Build OK"

    log_info "cargo test --workspace  ->  analysis/test_output.txt"
    set +e
    cargo test --workspace 2>&1 | tee "${ANALYSIS_DIR}/test_output.txt" | tail -40
    local test_status=${PIPESTATUS[0]}
    set -e

    if [ $test_status -ne 0 ]; then
        log_error "Tests FAILED (exit ${test_status}) - see analysis/test_output.txt"
        return $test_status
    fi
    log_success "Tests OK"
    log_success "verify complete - outputs in analysis/build_output.txt, analysis/test_output.txt"
}

# Seed data verification.
# Two seed sources land on Postgres connect (inventory-service):
#   1. Legacy demo flights (DEMO_FLIGHT_ID) — kept for test continuity.
#   2. Deterministic Aurora Air network from fixtures/seed-network.json
#      (N1 seed loader; stable UUIDv5 ids under namespace
#      53454544-0000-5000-8000-000000000001, AC-22).
# This command verifies both are queryable through the inventory API.
seed_data() {
    log_info "Verifying seed data via inventory API..."

    if ! curl -s -f "http://localhost:8080/healthz" >/dev/null 2>&1; then
        log_error "inventory-service not running. Start with './run.sh start'"
        exit 1
    fi

    # 1. Legacy demo flight
    local response
    response=$(curl -s -X POST http://localhost:8080/v1/inventory/availability \
        -H 'content-type: application/json' \
        -d '{"itinerary":[{"flight_id":"40008000-0000-0000-0000-000000000101","cabin":"Y"}]}')

    local available
    available=$(echo "$response" | python3 -c "import json,sys; print(json.load(sys.stdin)['itinerary_available'])")
    log_success "Demo seed verified: ${available} seats available on demo flight Y cabin"

    # 2. Deterministic fixture network: FLT-AX100-20270101 (DEN-LAX 07:00,
    #    A321neo). id = uuid5(namespace, "FLT-AX100-20270101").
    local fixture_flight_id
    fixture_flight_id=$(python3 -c "import uuid; print(uuid.uuid5(uuid.UUID('53454544-0000-5000-8000-000000000001'), 'FLT-AX100-20270101'))")
    log_info "Fixture flight FLT-AX100-20270101 -> ${fixture_flight_id}"

    response=$(curl -s -X POST http://localhost:8080/v1/inventory/availability \
        -H 'content-type: application/json' \
        -d "{\"itinerary\":[{\"flight_id\":\"${fixture_flight_id}\",\"cabin\":\"Y\"}]}")

    available=$(echo "$response" | python3 -c "import json,sys; print(json.load(sys.stdin)['itinerary_available'])")
    if [ "${available}" != "176" ]; then
        log_error "Fixture network check FAILED: expected 176 Y seats on FLT-AX100-20270101 (176 = buckets 70+52 + pool 54), got '${available}'"
        exit 1
    fi
    log_success "Fixture network verified: ${available} Y seats on FLT-AX100-20270101 (buckets 70+52 + pool 54)"

    # 3. N2 flights API: the fixture network must be listable/filterable and
    #    each flight retrievable by id (GET /v1/flights, GET /v1/flights/{id}).
    local flights_response flights_count has_ax100 flight_status
    flights_response=$(curl -s "http://localhost:8080/v1/flights?date_from=2027-01-01&date_to=2027-01-01&limit=100")
    flights_count=$(echo "$flights_response" | python3 -c "import json,sys; print(len(json.load(sys.stdin)['items']))")
    if [ "${flights_count}" -lt 32 ]; then
        log_error "Flights list check FAILED: expected >= 32 flights on 2027-01-01 (32 fixture legs + 2 demo), got '${flights_count}'"
        exit 1
    fi
    has_ax100=$(echo "$flights_response" | python3 -c "import json,sys; print(any(i['flight_number']=='AX100' for i in json.load(sys.stdin)['items']))")
    if [ "${has_ax100}" != "True" ]; then
        log_error "Flights list check FAILED: AX100 missing from 2027-01-01 results"
        exit 1
    fi
    log_success "Flights API verified: ${flights_count} flights on 2027-01-01 (fixture network + demo), AX100 present"

    flight_status=$(curl -s -o /dev/null -w '%{http_code}' "http://localhost:8080/v1/flights/${fixture_flight_id}")
    if [ "${flight_status}" != "200" ]; then
        log_error "GET /v1/flights/${fixture_flight_id} returned HTTP ${flight_status}, expected 200"
        exit 1
    fi
    log_success "Flight detail verified: GET /v1/flights/{id} -> 200"
}

logs() {
    local name="${1:-}"
    if [ -n "${name}" ]; then
        local log_file="${LOG_DIR}/${name}.log"
        if [ -f "${log_file}" ]; then
            tail -f "${log_file}"
        else
            log_warn "Log file not found: ${log_file}"
        fi
    elif [ -d "${LOG_DIR}" ]; then
        tail -f "${LOG_DIR}"/*.log
    else
        log_warn "Log directory not found: ${LOG_DIR}"
    fi
}

# Main command dispatcher
case "${1:-}" in
    start)
        start_services
        ;;
    stop)
        stop_services
        ;;
    down)
        stop_services
        stop_infra
        ;;
    restart)
        stop_services
        sleep 2
        start_services
        ;;
    status)
        status
        ;;
    build)
        build_workspace
        ;;
    verify)
        verify
        ;;
    seed)
        seed_data
        ;;
    db:start)
        check_docker
        ensure_container "${DB_CONTAINER_NAME}" "${DB_IMAGE}" \
            -e POSTGRES_PASSWORD="${DB_PASSWORD}" \
            -e POSTGRES_DB="${DB_NAME}" \
            -e POSTGRES_USER="${DB_USER}" \
            -p "${DB_PORT}:5432"
        wait_ready "Database (${DB_IMAGE})" 60 db_ready
        ;;
    db:stop)
        check_docker
        if docker ps -q -f name="${DB_CONTAINER_NAME}" | grep -q .; then
            docker stop "${DB_CONTAINER_NAME}" >/dev/null
            log_success "Database stopped"
        else
            log_warn "Database container not running"
        fi
        ;;
    db:restart)
        check_docker
        docker rm -f "${DB_CONTAINER_NAME}" >/dev/null 2>&1 || true
        "$0" db:start
        ;;
    logs)
        logs "${2:-}"
        ;;
    *)
        echo "Usage: $0 {start|stop|down|restart|status|build|verify|seed|db:start|db:stop|db:restart|logs [service]}"
        echo ""
        echo "Commands:"
        echo "  start        - Start infrastructure (TimescaleDB, Redis, NATS) + all five services"
        echo "  stop         - Stop all services (infrastructure keeps running)"
        echo "  down         - Stop services and infrastructure containers"
        echo "  restart      - Restart services"
        echo "  status       - Show status of infrastructure and services"
        echo "  build        - cargo build --workspace"
        echo "  verify       - cargo build + cargo test; writes REAL output to analysis/"
        echo "  seed         - Verify demo seed data via inventory API (services must be running)"
        echo "  db:start     - Start the database container only"
        echo "  db:stop      - Stop the database container"
        echo "  db:restart   - Recreate the database container (fresh dev data)"
        echo "  logs [name]  - Follow service logs (default: all)"
        echo ""
        echo "Environment variables (optional):"
        echo "  RUST_LOG     - tracing filter for services (default: info,sqlx=warn)"
        echo ""
        echo "Ports (DD-06): inventory 8080, product 8081, rules 8082, offer 8083, order 8084;"
        echo "               gateway 8090 (N9/N10), PG 5433, Redis 6379, NATS 4222/8222"
        exit 1
        ;;
esac