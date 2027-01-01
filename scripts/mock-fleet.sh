#!/usr/bin/env bash
set -euo pipefail

usage() {
    echo "Usage: $0 COUNT (1–32)" >&2
    exit 2
}

if (( $# != 1 )) || [[ ! "$1" =~ ^[1-9][0-9]*$ ]]; then
    usage
fi

count="$1"

if (( count > 32 )); then
    usage
fi

command -v tmux >/dev/null 2>&1 || {
    echo "tmux is required." >&2
    exit 1
}

command -v bluos_mock >/dev/null 2>&1 || {
    echo "bluos_mock isn't installed or isn't on your PATH." >&2
    echo "From the repository root, run: cargo install --path . --bin bluos_mock" >&2
    exit 1
}

bin="$(command -v bluos_mock)"
session="bluos-mocks"
iface=$(ip route get 8.8.8.8 | awk '{for(i=1;i<=NF;i++) if($i=="dev"){print $(i+1); exit}}')
broadcast=$(ip -o -4 addr show dev "$iface" | awk '$5=="brd"{print $6; exit}')

for ((i = 0; i < count; i++)); do
    number=$((i + 1))
    printf -v name 'Mock Player %02d' "$number"
    api_port=$((11000 + i))
    web_port=$((12000 + i))

    printf -v pane_cmd 'exec env %q %q %q %q %q %q' \
        'RUST_LOG=bluos_mock=debug,info' \
        "$bin" \
        "--api-port=$api_port" \
        "--web-port=$web_port" \
        "--broadcast=$broadcast" \
        "--name=$name"

    if (( i == 0 )); then
        tmux new-session -d -s "$session" -n "Mock Players" "$pane_cmd"
    else
        tmux split-window -d -t "${session}:0" "$pane_cmd"
        tmux select-layout -t "${session}:0" tiled
    fi
done

tmux bind-key -n C-c kill-session -t "=$session"

if [[ -n "${TMUX:-}" ]]; then
    tmux switch-client -t "${session}:0"
else
    tmux attach-session -t "=$session"
fi
