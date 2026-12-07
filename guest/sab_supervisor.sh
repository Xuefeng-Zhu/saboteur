#!/bin/sh

relaunch=${1:-devb-virtio virtio qsize=64}
MOUNT=${MOUNT:-/sab}
DEV=${DEV:-/dev/hd1}
FS=${FS:-qnx6}

unix_ms()
{
    # QNX date provides Unix seconds through %s.
    seconds=$(date +%s) || return 1
    printf '%s\n' "$((seconds * 1000))"
}

driver_running()
{
    # pidin lists the QNX processes. Match the process name or its full path.
    pidin -p devb-virtio | awk '
        {
            for (i = 1; i <= NF; ++i)
                if ($i ~ /(^|\/)devb-virtio$/)
                    found = 1
        }
        END { exit !found }
    '
}

mounted()
{
    mount | awk -v target="$MOUNT" '
        ($2 == "on" && $3 == target) || $2 == target { found = 1 }
        END { exit !found }
    '
}

printf 'SAB SUPERVISOR up t=%s\n' "$(unix_ms)"
while :; do
    if ! driver_running; then
        down=$(unix_ms)
        printf 'SAB SUPERVISOR driver_down t=%s\n' "$down"
        sh -c "$relaunch" &
        until driver_running; do
            sleep 0.5
        done
        if ! mounted; then
            mount -t "$FS" "$DEV" "$MOUNT"
        fi
        up=$(unix_ms)
        printf 'SAB SUPERVISOR driver_up t=%s restart_ms=%s\n' "$up" "$((up - down))"
    fi
    sleep 0.5
done
