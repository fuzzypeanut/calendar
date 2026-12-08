#!/usr/bin/env bash
set -euo pipefail
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
docker run --rm --name "fp-calendar-storage-$$" --network none \
    --tmpfs /var/lib/postgresql -v "$root:/calendar:ro" \
    -e "CALENDAR_LOAD_SECONDS=${CALENDAR_LOAD_SECONDS:-0}" \
    postgres:18.7-trixie@sha256:64c8b0d31e4ab6ea665e8426ea406a94bf52de3c05b3a4a8bf713704eefa9328 \
    bash -ceu '
        export PGDATA=/var/lib/postgresql/calendar
        mkdir -p "$PGDATA"
        chown postgres:postgres "$PGDATA"
        gosu postgres initdb --auth-local=trust --auth-host=reject >/dev/null
        gosu postgres pg_ctl start -o "-c listen_addresses= -c unix_socket_directories=/tmp" -w >/dev/null
        psql -h /tmp -U postgres -f /calendar/tests/storage.sql
        if [ "$CALENDAR_LOAD_SECONDS" -gt 0 ]; then
            cd /tmp
            pgbench -h /tmp -U postgres -d postgres --no-vacuum --protocol=prepared \
                --client=8 --jobs=2 --time="$CALENDAR_LOAD_SECONDS" --log -f /calendar/tests/range-load.sql
            awk "{ print \$3 }" pgbench_log.* | sort -n > calendar-latencies
            awk -v count="$(wc -l <calendar-latencies)" \
                "NR == int(count * .50) { print \"p50 (us)\", \$1 }
                 NR == int(count * .95) { print \"p95 (us)\", \$1 }
                 NR == int(count * .99) { print \"p99 (us)\", \$1 }" calendar-latencies
            if [ -r /sys/fs/cgroup/cpu.stat ]; then cat /sys/fs/cgroup/cpu.stat; fi
            if [ -r /sys/fs/cgroup/memory.peak ]; then
                printf "Container peak memory (bytes): "
                cat /sys/fs/cgroup/memory.peak
            fi
        fi
        gosu postgres pg_ctl stop -m fast -w >/dev/null
    '
