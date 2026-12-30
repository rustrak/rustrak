#!/usr/bin/env bash
# The Linux A/B lab: builds `main` (baseline) and the working tree (candidate)
# inside a Linux container, then runs `rustrak-bench lab` there, which starts
# each server as a child process and reads its memory from /proc.
#
#   scripts/lab.sh                          # ingest, SQLite, 3 rounds main vs wt
#   scripts/lab.sh --scenario backlog --runs 1
#   scripts/lab.sh --postgres               # ingest against a postgres:19 container
#   scripts/lab.sh --no-baseline --also arena:MALLOC_ARENA_MAX=2
#   scripts/lab.sh --release                # the repo's real release profile (LTO)
#   scripts/lab.sh --vps 1:512:300          # the server as on a small VPS: 1 CPU, 512 MiB, 300 IOPS
#   scripts/lab.sh -- --duration 30 --strace   # anything after -- goes to `lab`
#
# Everything persists in Docker volumes named rustrak-bench-* (cargo registry,
# one target dir per tree, the binaries, the run data, the mixed-scenario seed).
# `scripts/lab.sh --wipe` removes them and the toolchain image.
set -euo pipefail

REPO=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)
RUST=$(sed -n 's/^channel *= *"\(.*\)"/\1/p' "$REPO/rust-toolchain.toml")
IMAGE="rustrak-bench-toolchain:$RUST"
NET=rustrak-bench-net
PG=rustrak-bench-pg19
RESULTS="$REPO/packages/benchmarks/results/lab"

SCENARIO=ingest RUNS=3 BACKEND=sqlite PROFILE=lab BASELINE=1 TMPFS=0 BUILD_ONLY=0 VPS=
ALSO=() LAB_ARGS=()
while [ $# -gt 0 ]; do
    case "$1" in
        --scenario) SCENARIO=$2; shift 2 ;;
        --runs) RUNS=$2; shift 2 ;;
        --postgres) BACKEND=postgres; shift ;;
        --release) PROFILE=release; shift ;;
        --no-baseline) BASELINE=0; shift ;;
        --also) ALSO+=("$2"); shift 2 ;;
        --tmpfs) TMPFS=1; shift ;;
        --vps) VPS=$2; shift 2 ;;
        --build-only) BUILD_ONLY=1; shift ;;
        --wipe)
            docker rm -f "$PG" rustrak-bench-pg >/dev/null 2>&1 || true
            docker volume ls -q --filter name=rustrak-bench- | xargs -r docker volume rm
            docker network rm "$NET" >/dev/null 2>&1 || true
            docker image rm "$IMAGE" 2>/dev/null || true
            exit 0 ;;
        --) shift; LAB_ARGS=("$@"); break ;;
        *) echo "unknown option $1 (see the header of $0)" >&2; exit 2 ;;
    esac
done

NCPU=$(docker info --format '{{.NCPU}}')
# --vps CPUS:MEMORY_MIB[:IOPS]: the server alone in a cgroup with that much
# memory (page cache included, as on a real machine) and disk, on that many
# cores. The load generator stays outside it.
VPS_CPUS='' VPS_MEM='' VPS_IOPS='' BIN_DIR=/bins
if [ -n "$VPS" ]; then
    IFS=: read -r VPS_CPUS VPS_MEM VPS_IOPS <<<"$VPS"
    if ! [[ "$VPS_CPUS" =~ ^[1-9][0-9]*$ && "$VPS_MEM" =~ ^[1-9][0-9]*$ && "$VPS_IOPS" =~ ^([1-9][0-9]*)?$ ]] ||
        [ "$VPS_CPUS" -ge "$NCPU" ]; then
        echo "--vps takes CPUS:MEMORY_MIB[:IOPS], with fewer CPUs than Docker's $NCPU" >&2
        exit 2
    fi
    if [ "$BACKEND" = postgres ] || { [ -n "$VPS_IOPS" ] && [ "$TMPFS" = 1 ]; }; then
        echo "--vps limits the server process only: not with --postgres, and no IOPS on --tmpfs" >&2
        exit 2
    fi
    SERVER_CPUS=0-$((VPS_CPUS - 1)) LOAD_CPUS=$VPS_CPUS-$((NCPU - 1)) BIN_DIR=/vps
fi
SERVER_CPUS=${SERVER_CPUS:-0-3}
if [ -z "${LOAD_CPUS:-}" ] && [ "$NCPU" -lt 5 ]; then
    echo "Docker has $NCPU CPUs: the defaults need 5 or more; set SERVER_CPUS and LOAD_CPUS" >&2
    exit 1
fi
LOAD_CPUS=${LOAD_CPUS:-4-$((NCPU - 1))}
JOBS=${CARGO_BUILD_JOBS:-$NCPU}

# ── Toolchain image: the repo's Rust plus strace ────────────────────────────
if ! docker image inspect "$IMAGE" >/dev/null 2>&1; then
    echo "building $IMAGE"
    docker build -q -t "$IMAGE" - <<EOF
FROM rust:${RUST}-slim-bookworm
RUN apt-get update && apt-get install -y --no-install-recommends build-essential strace procps \
    && rm -rf /var/lib/apt/lists/*
EOF
fi

in_box() {
    docker run --rm -i \
        -v rustrak-bench-cargo:/usr/local/cargo/registry \
        -v rustrak-bench-src:/src \
        -v rustrak-bench-target-main:/target/main \
        -v rustrak-bench-target-wt:/target/wt \
        -v rustrak-bench-target-tools:/target/tools \
        -v rustrak-bench-bin:/bins \
        -e CARGO_BUILD_JOBS="$JOBS" \
        "$IMAGE" bash -euo pipefail -c "$1"
}

# ── Sources: main via git archive (only when main moved), the working tree
#    copied as it is now, so a run measures one fixed snapshot ──────────────
# The baseline: `main`, or any ref (BASE=origin/main in a worktree without one).
BASE=${BASE:-main}
MAIN_SHA=$(git -C "$REPO" rev-parse "$BASE")
if [ "$BASELINE" = 1 ]; then
    if [ "$(in_box 'cat /src/main/.sha 2>/dev/null || true')" != "$MAIN_SHA" ]; then
        echo "baseline: $BASE @ ${MAIN_SHA:0:9}"
        git -C "$REPO" archive "$BASE" apps/server |
            in_box "rm -rf /src/main && mkdir -p /src/main && tar -x -C /src/main && echo $MAIN_SHA > /src/main/.sha"
    fi
fi
copy_tree() { # <repo-relative dir> <dest under /src>
    (cd "$REPO" && COPYFILE_DISABLE=1 tar --no-xattrs -cf - \
        --exclude="$1/target" --exclude="$1/static" --exclude="$1/results" --exclude="$1/.env" "$1") |
        in_box "rm -rf /src/$2.new && mkdir -p /src/$2.new && tar -x -C /src/$2.new 2>/dev/null \
                && rm -rf /src/$2 && mv /src/$2.new /src/$2"
}
copy_tree apps/server wt
copy_tree packages/benchmarks tools
WT_DIFF=$(git -C "$REPO" diff "$BASE" --stat -- apps/server | tail -1 | sed 's/^ *//')

# ── Builds (incremental: the target dirs live in volumes) ──────────────────
if [ "$PROFILE" = lab ]; then
    # A fast release: no LTO, 16 codegen units, incremental. For A/B work;
    # --release gives the shipped profile for final numbers.
    PROFILE_ARGS="--config 'profile.lab.inherits=\"release\"' --config profile.lab.lto=false \
        --config profile.lab.codegen-units=16 --config profile.lab.incremental=true --profile lab"
else
    PROFILE_ARGS="--release"
fi
FEATURES=""
[ "$BACKEND" = postgres ] && FEATURES="--no-default-features --features postgres"
TREES="wt"
[ "$BASELINE" = 1 ] && TREES="main wt"
build_cmd=""
# main compiles with its own Rust, so a toolchain bump is measured too.
MAIN_RUST=$RUST
[ "$BASELINE" = 1 ] &&
    MAIN_RUST=$(git -C "$REPO" show "$BASE":rust-toolchain.toml | sed -n 's/^channel *= *"\(.*\)"/\1/p')
for tree in $TREES; do
    cargo="cargo"
    if [ "$tree" = main ] && [ "$MAIN_RUST" != "$RUST" ]; then
        build_cmd+="rustup -q toolchain install $MAIN_RUST --profile minimal; "
        cargo="cargo +$MAIN_RUST"
    fi
    # `;` not `&&` before cp: a failed build must end the list so `-e` stops
    # here instead of leaving last run's binary in /bins to be measured.
    build_cmd+="cd /src/$tree/apps/server && CARGO_TARGET_DIR=/target/$tree $cargo build --locked -q $PROFILE_ARGS $FEATURES --bin rustrak; \
        cp /target/$tree/$PROFILE/rustrak /bins/$tree-$BACKEND-$PROFILE; "
done
build_cmd+="cd /src/tools/packages/benchmarks && CARGO_TARGET_DIR=/target/tools cargo build --locked -q \
    --config 'profile.lab.inherits=\"release\"' --config profile.lab.lto=false --config profile.lab.codegen-units=16 --profile lab"
echo "building ($PROFILE profile, $BACKEND): $TREES + load generator"
start=$(date +%s)
in_box "$build_cmd"
echo "built in $(($(date +%s) - start)) s"
[ "$BUILD_ONLY" = 1 ] && exit 0

# ── Run ─────────────────────────────────────────────────────────────────────
VARIANTS=()
[ "$BASELINE" = 1 ] && VARIANTS+=(--variant "main=$BIN_DIR/main-$BACKEND-$PROFILE")
VARIANTS+=(--variant "wt=$BIN_DIR/wt-$BACKEND-$PROFILE")
for spec in ${ALSO[@]+"${ALSO[@]}"}; do # name:K=V[,K=V]
    name=${spec%%:*}
    VARIANTS+=(--variant "$name=$BIN_DIR/wt-$BACKEND-$PROFILE")
    IFS=, read -ra kvs <<<"${spec#*:}"
    for kv in "${kvs[@]}"; do VARIANTS+=(--env "$name:$kv"); done
done
if [ "$SCENARIO" = mixed ]; then
    for tree in $TREES; do
        key=$(in_box "ls /src/$tree/apps/server/migrations/sqlite | sha256sum | cut -c1-12")
        VARIANTS+=(--seed "$tree=/seed/$tree-$key")
    done
    # An --also variant runs the working tree's binary on its seed.
    for spec in ${ALSO[@]+"${ALSO[@]}"}; do
        VARIANTS+=(--seed "${spec%%:*}=/seed/wt-$key")
    done
fi

DOCKER_ARGS=(--rm --name rustrak-bench-lab --cap-add SYS_PTRACE
    -v rustrak-bench-bin:/bins:ro -v rustrak-bench-target-tools:/target/tools:ro
    -v rustrak-bench-seed:/seed -v "$RESULTS:/results")
if [ "$TMPFS" = 1 ]; then
    DOCKER_ARGS+=(--tmpfs /data:size=8g) # CPU-only control: no disk at all
else
    DOCKER_ARGS+=(-v rustrak-bench-data:/data)
fi
PG_ARGS=()
if [ "$BACKEND" = postgres ]; then
    docker network inspect "$NET" >/dev/null 2>&1 || docker network create "$NET" >/dev/null
    if ! docker inspect "$PG" >/dev/null 2>&1; then
        docker run -d --name "$PG" --network "$NET" -e POSTGRES_PASSWORD=bench \
            -v rustrak-bench-pgdata19:/var/lib/postgresql postgres:19 >/dev/null
    fi
    docker start "$PG" >/dev/null # a no-op unless a Docker restart stopped it
    for _ in $(seq 60); do
        docker exec "$PG" pg_isready -U postgres >/dev/null 2>&1 && break
        sleep 1
    done
    docker exec "$PG" pg_isready -U postgres >/dev/null 2>&1 ||
        { docker logs --tail 20 "$PG" >&2; echo "$PG not ready after 60 s" >&2; exit 1; }
    DOCKER_ARGS+=(--network "$NET")
    PG_ARGS=(--postgres "postgres://postgres:bench@$PG:5432")
fi
# The cgroup: this shell moves out of the root one so it can hand memory and
# io down, and each binary gets a wrapper that joins `server` before it execs.
# It also drops the database from the page cache: `mixed` restores it from
# outside `server`, and pages cached there are free for the server to read.
ENTER=()
if [ -n "$VPS" ]; then
    DOCKER_ARGS+=(--privileged -e "VPS_MEM=$VPS_MEM" -e "VPS_IOPS=$VPS_IOPS")
    ENTER=(bash -euc '
        cg=/sys/fs/cgroup
        mkdir $cg/lab $cg/server /vps
        echo $$ > $cg/lab/cgroup.procs
        echo "+memory +io" > $cg/cgroup.subtree_control
        echo $((VPS_MEM * 1024 * 1024)) > $cg/server/memory.max
        echo 0 > $cg/server/memory.swap.max
        if [ -n "$VPS_IOPS" ]; then
            disk=$(readlink -f /sys/dev/block/$(mountpoint -d /data))
            [ -e $disk/partition ] && disk=$(dirname $disk)
            echo "$(cat $disk/dev) riops=$VPS_IOPS wiops=$VPS_IOPS" > $cg/server/io.max
        fi
        for bin in /bins/*; do
            printf "#!/bin/sh\necho \$\$ > $cg/server/cgroup.procs\nfor f in rustrak.db*; do [ -e \"\$f\" ] && dd if=\"\$f\" iflag=nocache count=0 status=none; done\nexec $bin \"\$@\"\n" > /vps/${bin##*/}
            chmod +x /vps/${bin##*/}
        done
        exec "$@"' lab)
fi
mkdir -p "$RESULTS"
docker run "${DOCKER_ARGS[@]}" "$IMAGE" ${ENTER[@]+"${ENTER[@]}"} \
    taskset -c "$LOAD_CPUS" /target/tools/lab/rustrak-bench lab \
    --scenario "$SCENARIO" --runs "$RUNS" --server-cpus "$SERVER_CPUS" \
    --results-dir /results "${VARIANTS[@]}" ${PG_ARGS[@]+"${PG_ARGS[@]}"} \
    --meta "main=$MAIN_SHA" --meta "wt_diff=$WT_DIFF" --meta "profile=$PROFILE" \
    --meta "backend=$BACKEND" --meta "tmpfs=$TMPFS" --meta "vps=$VPS" --meta "cpus=server:$SERVER_CPUS,load:$LOAD_CPUS" \
    ${LAB_ARGS[@]+"${LAB_ARGS[@]}"}
[ "$BACKEND" = postgres ] && docker rm -f "$PG" >/dev/null
exit 0
