#!/bin/sh

: "${DRIVER:?set DRIVER to the process name}"
: "${RELAUNCH:?set RELAUNCH to the driver launch command}"

unix_ms()
{
    seconds=$(date +%s) || return 1
    printf '%s\n' "$((seconds * 1000))"
}

driver_running()
{
    pidin -p "$DRIVER" | awk -v driver="$DRIVER" '
        {
            for (i = 1; i <= NF; ++i) {
                name = $i
                sub(/^.*\//, "", name)
                if (name == driver)
                    found = 1
            }
        }
        END { exit !found }
    '
}

printf 'SAB SUPERVISOR up t=%s\n' "$(unix_ms)"
while :; do
    # two consecutive misses 0.5 s apart: a single pidin miss was seen once while the driver kept running
    if ! driver_running && { sleep 0.5; ! driver_running; }; then
        down=$(unix_ms)
        printf 'SAB SUPERVISOR driver_down t=%s\n' "$down"
        sh -c "$RELAUNCH" &
        until driver_running && { [ -z "${WAITPATH:-}" ] || waitfor "$WAITPATH" 0.5; }; do
            sleep 0.5
        done
        up=$(unix_ms)
        printf 'SAB SUPERVISOR driver_up t=%s restart_ms=%s\n' "$up" "$((up - down))"
    fi
    sleep 0.5
done
