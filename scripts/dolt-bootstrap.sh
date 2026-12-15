#!/usr/bin/env bash
# Bring up the Dolt server that backs the graph.
#
# Dolt is a real dependency to install, run and operate, and a cost of choosing
# it; this is its bootstrap.
#
# The graph is itself a git-backed database: `dolt log`, `dolt diff` and
# `dolt merge` work on the memory the same way they work on the code, which is
# what lets two agents keep divergent belief branches and reconcile them.
set -euo pipefail

VYBELOG_DOLT_DIR="${VYBELOG_DOLT_DIR:-$HOME/.local/share/vybelog/dolt}"
VYBELOG_DOLT_PORT="${VYBELOG_DOLT_PORT:-3399}"
DOLT_BIN="${DOLT_BIN:-$(command -v dolt || echo "$HOME/.local/bin/dolt")}"

if [ ! -x "$DOLT_BIN" ]; then
  echo "dolt not found. Install it:" >&2
  echo "  curl -L https://github.com/dolthub/dolt/releases/latest/download/dolt-linux-amd64.tar.gz \\" >&2
  echo "    | tar xz -C /tmp && install /tmp/dolt-linux-amd64/bin/dolt ~/.local/bin/dolt" >&2
  exit 1
fi

PIDFILE="$VYBELOG_DOLT_DIR/sql-server.pid"

# Whether $1 is a `dolt sql-server` for this data directory and port: its
# command line says so and its working directory (where `start` ran it) is the
# data directory. A pid that is anything else is never signalled.
is_our_server() {
  local pid="$1" cmd cwd
  [ -r "/proc/$pid/cmdline" ] || return 1
  cmd="$(tr '\0' ' ' < "/proc/$pid/cmdline")"
  case "$cmd" in
    *dolt*" sql-server "*"--port $VYBELOG_DOLT_PORT "*) ;;
    *) return 1 ;;
  esac
  cwd="$(readlink -f "/proc/$pid/cwd" 2>/dev/null || true)"
  [ "$cwd" = "$(readlink -f "$VYBELOG_DOLT_DIR")" ]
}

# The pid listening on the configured port, if `ss` can say.
listener_pid() {
  command -v ss >/dev/null 2>&1 || return 0
  ss -Hltnp "sport = :$VYBELOG_DOLT_PORT" 2>/dev/null \
    | sed -n 's/.*pid=\([0-9][0-9]*\).*/\1/p' | head -n 1
}

case "${1:-start}" in
  start)
    mkdir -p "$VYBELOG_DOLT_DIR"
    cd "$VYBELOG_DOLT_DIR"
    if [ ! -d .dolt ]; then
      "$DOLT_BIN" init -b main --name "vybelog" --email "vybelog@localhost"
      echo "initialised dolt repository at $VYBELOG_DOLT_DIR"
    fi
    if timeout 2 bash -c "</dev/tcp/127.0.0.1/$VYBELOG_DOLT_PORT" 2>/dev/null; then
      echo "dolt sql-server already listening on 127.0.0.1:$VYBELOG_DOLT_PORT"
      exit 0
    fi
    # Loopback only: no cloud, and no authentication beyond loopback.
    # Dolt 2.x removed `--user`/`--password` from sql-server; the initial
    # superuser is `root@localhost` with no password, and further users are
    # created with CREATE USER / GRANT. (`dolt sql-client` was removed too.)
    nohup "$DOLT_BIN" sql-server \
      --host 127.0.0.1 --port "$VYBELOG_DOLT_PORT" \
      > "$VYBELOG_DOLT_DIR/sql-server.log" 2>&1 &
    echo $! > "$PIDFILE"
    for _ in $(seq 1 40); do
      if timeout 1 bash -c "</dev/tcp/127.0.0.1/$VYBELOG_DOLT_PORT" 2>/dev/null; then
        echo "dolt sql-server up on 127.0.0.1:$VYBELOG_DOLT_PORT (pid $!)"
        exit 0
      fi
      sleep 0.25
    done
    echo "dolt sql-server failed to start; see $VYBELOG_DOLT_DIR/sql-server.log" >&2
    exit 1
    ;;
  stop)
    # Only the pid `start` recorded, or else the listener on the configured
    # port, and only after checking it is our server: never a pattern kill.
    pid=""
    if [ -r "$PIDFILE" ]; then
      pid="$(cat "$PIDFILE")"
      case "$pid" in ''|*[!0-9]*) pid="" ;; esac
    fi
    if [ -z "$pid" ] || ! is_our_server "$pid"; then
      pid="$(listener_pid)"
    fi
    if [ -n "$pid" ] && is_our_server "$pid"; then
      kill "$pid"
      for _ in $(seq 1 40); do
        kill -0 "$pid" 2>/dev/null || break
        sleep 0.25
      done
      rm -f "$PIDFILE"
      echo "stopped (pid $pid)"
    else
      rm -f "$PIDFILE"
      if timeout 2 bash -c "</dev/tcp/127.0.0.1/$VYBELOG_DOLT_PORT" 2>/dev/null; then
        echo "something listens on 127.0.0.1:$VYBELOG_DOLT_PORT but it is not a dolt sql-server of $VYBELOG_DOLT_DIR; not touched" >&2
        exit 1
      fi
      echo "not running"
    fi
    ;;
  status)
    if timeout 2 bash -c "</dev/tcp/127.0.0.1/$VYBELOG_DOLT_PORT" 2>/dev/null; then
      echo "listening on 127.0.0.1:$VYBELOG_DOLT_PORT"
    else
      echo "not listening on 127.0.0.1:$VYBELOG_DOLT_PORT"; exit 1
    fi
    ;;
  *)
    echo "usage: $0 {start|stop|status}" >&2; exit 2 ;;
esac
