#!/usr/bin/env bash
# Install vybelog into this machine's Claude Code configuration.
#
# What this changes, exactly:
#   ~/.local/bin/vybelog, ~/.local/bin/vybelog-mcp   (binaries)
#   ~/.claude/hooks/vybelog-*.sh                  (copies of hooks/)
#   ~/.claude/settings.json                    (adds eight hook entries; backed up first)
#   claude mcp add                             (registers the graph server over HTTP)
#
# With --autostart, additionally:
#   ~/.config/systemd/user/vybelog-*.service  (and enables them)
#
# With --opencode, additionally (docs/08 §6.1; add --no-hooks --no-mcp for opencode alone):
#   harnesses/node_modules                     (bun install, from the lockfile)
#   ~/.config/opencode/plugins/vybelog         (a link to harnesses/opencode, for every project)
#   ~/.config/vybelog/harness.toml             (only where there is none, and only to name a
#                                              server or CLI other than the settings' defaults)
# --remove-opencode removes that link and does nothing else.
#
# With --claude-mod, additionally (docs/09; add --no-hooks --no-mcp for the mod alone):
#   claude plugin marketplace add harnesses/claude-code   (a folder marketplace, `vybelog-local`)
#   claude plugin install vybelog@vybelog-local --scope user
#                                              (read from the checkout itself, for every project)
#   ~/.config/vybelog/harness.toml             (as --opencode writes it)
# --remove-claude-mod uninstalls the mod and removes the marketplace, and does nothing else.
#
# Autostart stays opt-in: the MCP registration in ~/.claude.json survives a
# reboot, so without it Claude Code comes back pointing at a port nothing is
# listening on. That asymmetry is the whole reason this flag exists rather than
# living only in scripts/systemd/README.md.
#
# Idempotent: re-running replaces the binaries and leaves settings.json with the
# same eight entries rather than accumulating duplicates.
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN_DIR="${BIN_DIR:-$HOME/.local/bin}"
CLAUDE_DIR="${CLAUDE_DIR:-$HOME/.claude}"
HOOK_DIR="$CLAUDE_DIR/hooks"
SETTINGS="$CLAUDE_DIR/settings.json"
VYBELOG_DOLT_URL="${VYBELOG_DOLT_URL:-mysql://root@127.0.0.1:3399/vybelog}"
MCP_BIND="${MCP_BIND:-127.0.0.1:8377}"
# opencode's configuration directory, and the harnesses' settings beside vybelog's
# route tables, both under $XDG_CONFIG_HOME as opencode and the plugin read it.
case "${XDG_CONFIG_HOME:-}" in
  /*) CONFIG_HOME="$XDG_CONFIG_HOME" ;;
  *)  CONFIG_HOME="$HOME/.config" ;;
esac
OPENCODE_PLUGIN="$CONFIG_HOME/opencode/plugins/vybelog"
HARNESS_TOML="$CONFIG_HOME/vybelog/harness.toml"

DO_HOOKS=1; DO_MCP=1; DO_BUILD=1; DO_AUTOSTART=0; DO_OPENCODE=0; REMOVE_OPENCODE=0; DO_CLAUDE_MOD=0; REMOVE_CLAUDE_MOD=0
# The Claude Code mod, as a folder marketplace from this checkout.
CLAUDE_MARKETPLACE="vybelog-local"
CLAUDE_PLUGIN="vybelog@$CLAUDE_MARKETPLACE"
for arg in "$@"; do
  case "$arg" in
    --no-hooks) DO_HOOKS=0 ;;
    --no-mcp)   DO_MCP=0 ;;
    --no-build) DO_BUILD=0 ;;
    --autostart) DO_AUTOSTART=1 ;;
    --opencode) DO_OPENCODE=1 ;;
    --remove-opencode) REMOVE_OPENCODE=1 ;;
    --claude-mod) DO_CLAUDE_MOD=1 ;;
    --remove-claude-mod) REMOVE_CLAUDE_MOD=1 ;;
    -h|--help)
      echo "usage: $0 [--no-hooks] [--no-mcp] [--no-build] [--autostart] [--opencode] [--claude-mod]"
      echo "       $0 --remove-opencode"
      echo "       $0 --remove-claude-mod"
      exit 0 ;;
    *) echo "unknown option: $arg" >&2; exit 2 ;;
  esac
done

say() { printf '  %s\n' "$*"; }

# The harnesses' settings (docs/08 §6.2). Their defaults are this installer's: a
# file is written only to name another server or CLI, and only where there is
# none. After that it is the user's, and the settings screens'.
harness_settings() {
  if [ -e "$HARNESS_TOML" ]; then
    say "kept $HARNESS_TOML as it is"
  elif [ "$MCP_BIND" != 127.0.0.1:8377 ] || [ "$BIN_DIR" != "$HOME/.local/bin" ]; then
    mkdir -p "$(dirname "$HARNESS_TOML")"
    printf '[connection]\nserver = "http://%s"\nvybelog_bin = "%s"\n' "$MCP_BIND" "$BIN_DIR/vybelog" >"$HARNESS_TOML"
    say "wrote $HARNESS_TOML: server http://$MCP_BIND, CLI $BIN_DIR/vybelog"
  fi
}

# ---- removing the Claude Code mod --------------------------------------------
# The rollback of --claude-mod: the plugin and its marketplace go; the settings
# file stays, as for opencode. A second run finds nothing to remove.
if [ "$REMOVE_CLAUDE_MOD" = 1 ]; then
  command -v claude >/dev/null 2>&1 || { echo "--remove-claude-mod needs the claude CLI on PATH" >&2; exit 1; }
  if claude plugin uninstall "$CLAUDE_PLUGIN" --scope user >/dev/null 2>&1; then
    say "uninstalled $CLAUDE_PLUGIN"
  else
    say "$CLAUDE_PLUGIN was not installed"
  fi
  if claude plugin marketplace remove "$CLAUDE_MARKETPLACE" >/dev/null 2>&1; then
    say "removed the marketplace $CLAUDE_MARKETPLACE"
  fi
  say "sessions started from now on run without it; /reload-plugins in a running one"
  exit 0
fi

# ---- removing the opencode plugin --------------------------------------------
# The rollback of --opencode: the link goes, and the settings file stays, since
# other harnesses read it and it holds what the user chose.
if [ "$REMOVE_OPENCODE" = 1 ]; then
  if [ -L "$OPENCODE_PLUGIN" ]; then
    rm "$OPENCODE_PLUGIN"
    say "removed $OPENCODE_PLUGIN"
  elif [ -e "$OPENCODE_PLUGIN" ]; then
    echo "$OPENCODE_PLUGIN is not a link this script made; left as it is" >&2
    exit 1
  else
    say "there is no $OPENCODE_PLUGIN"
  fi
  say "restart opencode's background server to unload it: opencode service restart"
  exit 0
fi

echo "vybelog install"
echo "repo: $REPO"

# Fail before the long build, not after it.
if [ "$DO_OPENCODE" = 1 ]; then
  if [ "$DO_BUILD" = 1 ] && ! command -v bun >/dev/null 2>&1; then
    echo "--opencode needs Bun on PATH to install the plugin's packages (https://bun.sh)" >&2
    exit 1
  fi
  if [ "$DO_BUILD" = 0 ] && [ ! -d "$REPO/harnesses/opencode/node_modules" ]; then
    echo "--opencode --no-build: harnesses/opencode has no node_modules; run once without --no-build" >&2
    exit 1
  fi
fi
if [ "$DO_CLAUDE_MOD" = 1 ] && ! command -v claude >/dev/null 2>&1; then
  echo "--claude-mod needs the claude CLI on PATH" >&2
  exit 1
fi

# ---- binaries ---------------------------------------------------------------
if [ "$DO_BUILD" = 1 ]; then
  echo "building release binaries..."
  ( cd "$REPO" && cargo build --release -p vybelog-graph --features cli )
  # The MCP server is optional; a graph-only install is a valid configuration.
  if ( cd "$REPO" && cargo build --release -p vybelog-mcp 2>/dev/null ); then
    HAVE_MCP=1
  else
    HAVE_MCP=0
    say "vybelog-mcp did not build; installing the CLI only"
  fi
else
  HAVE_MCP=0
  [ -x "$REPO/target/release/vybelog-mcp" ] && HAVE_MCP=1
fi

mkdir -p "$BIN_DIR"
install -m 0755 "$REPO/target/release/vybelog" "$BIN_DIR/vybelog"
say "installed $BIN_DIR/vybelog"
if [ "$HAVE_MCP" = 1 ] && [ -x "$REPO/target/release/vybelog-mcp" ]; then
  install -m 0755 "$REPO/target/release/vybelog-mcp" "$BIN_DIR/vybelog-mcp"
  say "installed $BIN_DIR/vybelog-mcp"
fi

case ":$PATH:" in
  *":$BIN_DIR:"*) ;;
  *) say "NOTE: $BIN_DIR is not on your PATH" ;;
esac

# ---- hooks ------------------------------------------------------------------
if [ "$DO_HOOKS" = 1 ]; then
  mkdir -p "$HOOK_DIR"
  install -m 0755 "$REPO/hooks/vybelog-session-start.sh"  "$HOOK_DIR/vybelog-session-start.sh"
  install -m 0755 "$REPO/hooks/vybelog-post-commit.sh"    "$HOOK_DIR/vybelog-post-commit.sh"
  install -m 0755 "$REPO/hooks/vybelog-identity.sh"       "$HOOK_DIR/vybelog-identity.sh"
  install -m 0755 "$REPO/hooks/vybelog-subagent-start.sh" "$HOOK_DIR/vybelog-subagent-start.sh"
  install -m 0755 "$REPO/hooks/vybelog-subagent-stop.sh"  "$HOOK_DIR/vybelog-subagent-stop.sh"
  say "installed hooks into $HOOK_DIR"

  if [ -f "$SETTINGS" ]; then
    backup="$SETTINGS.vybelog-backup.$(date +%Y%m%d%H%M%S)"
    cp "$SETTINGS" "$backup"
    say "backed up settings to $backup"
  fi

  # Merge rather than overwrite, and de-duplicate by command path so that
  # re-running does not stack identical hooks.
  VYBELOG_HOOK_DIR="$HOOK_DIR" VYBELOG_SETTINGS="$SETTINGS" python3 - <<'PY'
import json, os, pathlib

settings_path = pathlib.Path(os.environ["VYBELOG_SETTINGS"])
hook_dir = os.environ["VYBELOG_HOOK_DIR"]

data = {}
if settings_path.exists() and settings_path.stat().st_size:
    data = json.loads(settings_path.read_text())

hooks = data.setdefault("hooks", {})

def ensure(event, matcher, command):
    entries = hooks.setdefault(event, [])
    # Matched per matcher: one script may serve several tools, each under a
    # matcher of its own.
    for entry in entries:
        if entry.get("matcher") != matcher:
            continue
        inner = entry.get("hooks", [])
        if any(h.get("command") == command for h in inner):
            return False
        # Reuse an existing group with the same matcher rather than adding a
        # second one that would fire alongside it.
        inner.append({"type": "command", "command": command})
        entry["hooks"] = inner
        return True
    item = {"hooks": [{"type": "command", "command": command}]}
    if matcher is not None:
        item["matcher"] = matcher
    entries.append(item)
    return True

changed = False
changed |= ensure("SessionStart", None, f"{hook_dir}/vybelog-session-start.sh")
changed |= ensure("PostToolUse", "Bash", f"{hook_dir}/vybelog-post-commit.sh")
# Identity is matched to the tools that take a name, so it costs nothing on any
# other call: `remember`, and `link` (which records its writer only when it
# voids an edge; the hook leaves every other `link` alone). The
# server's tools carry its registered name, which is `vybelog` at every scope
# this installer and register-project.sh use.
changed |= ensure("PreToolUse", "mcp__vybelog__remember", f"{hook_dir}/vybelog-identity.sh")
changed |= ensure("PreToolUse", "mcp__vybelog__link", f"{hook_dir}/vybelog-identity.sh")
# `hold` takes a writer's name too (docs/06 §2.5), so a lock is tied to the
# role that took it.
changed |= ensure("PreToolUse", "mcp__vybelog__hold", f"{hook_dir}/vybelog-identity.sh")
# `recall` takes the asker's name in `caller`, so a
# subagent's track binds and its directives reach its reads. The hook never
# touches `agent` there: that names whose notes to read.
changed |= ensure("PreToolUse", "mcp__vybelog__recall", f"{hook_dir}/vybelog-identity.sh")
changed |= ensure("SubagentStart", None, f"{hook_dir}/vybelog-subagent-start.sh")
# A subagent that finishes lets go of its locks and recorded processes
# (docs/06 §5.3); its session, and so its harness process, lives on.
changed |= ensure("SubagentStop", None, f"{hook_dir}/vybelog-subagent-stop.sh")

settings_path.parent.mkdir(parents=True, exist_ok=True)
settings_path.write_text(json.dumps(data, indent=2) + "\n")
print("  settings.json " + ("updated" if changed else "already had every hook"))
PY
fi

# ---- MCP registration -------------------------------------------------------
if [ "$DO_MCP" = 1 ] && [ -x "$BIN_DIR/vybelog-mcp" ]; then
  if command -v claude >/dev/null 2>&1; then
    # Streamable HTTP, never stdio: a stdio server is spawned per client, so it
    # cannot be the one shared long-lived process this design needs.
    claude mcp remove vybelog --scope user >/dev/null 2>&1 || true
    if claude mcp add --scope user --transport http vybelog "http://${MCP_BIND}/mcp" >/dev/null 2>&1; then
      say "registered MCP server 'vybelog' at http://${MCP_BIND}/mcp"
    else
      say "could not register the MCP server; add it yourself with:"
      say "  claude mcp add --scope user --transport http vybelog http://${MCP_BIND}/mcp"
    fi
  else
    say "claude CLI not found; skipping MCP registration"
  fi
fi

# ---- opencode -----------------------------------------------------------------
# One link, for every project: the plugin registers each project's /mcp/<project>
# itself, from the directory opencode runs in (docs/08 §3.1). opencode runs the
# plugin's TypeScript as it is, so "building" is installing its packages.
if [ "$DO_OPENCODE" = 1 ]; then
  PLUGIN_SRC="$REPO/harnesses/opencode"
  if [ "$DO_BUILD" = 1 ]; then
    ( cd "$REPO/harnesses" && bun install --frozen-lockfile >/dev/null )
    say "installed the plugin's packages"
  fi

  # The plugin is built against one opencode: its plugin API, and the OpenTUI and
  # Solid it bundles (docs/08 §6.1). Another version may work; the e2e tests say.
  pinned="$(sed -n 's/.*"@opencode\/plugin": "\([^"]*\)".*/\1/p' "$PLUGIN_SRC/package.json")"
  OPENCODE_BIN="${OPENCODE_BIN:-$(command -v opencode 2>/dev/null || echo "$HOME/.opencode/bin/opencode")}"
  if [ -x "$OPENCODE_BIN" ]; then
    have="$("$OPENCODE_BIN" --version 2>/dev/null | sed -n 's/^opencode v\{0,1\}//p' | head -n 1)"
    if [ "$have" != "$pinned" ]; then
      say "NOTE: the plugin is built against opencode $pinned; this is opencode ${have:-of an unknown version}."
      say "      Run its end-to-end tests before relying on it (docs/03 §3.19)."
    fi
  else
    say "NOTE: opencode was not found; linking the plugin anyway"
  fi

  if [ -L "$OPENCODE_PLUGIN" ] || [ ! -e "$OPENCODE_PLUGIN" ]; then
    mkdir -p "$(dirname "$OPENCODE_PLUGIN")"
    ln -sfn "$PLUGIN_SRC" "$OPENCODE_PLUGIN"
    say "linked $OPENCODE_PLUGIN -> $PLUGIN_SRC"
  else
    echo "$OPENCODE_PLUGIN exists and is not a link; move it aside and run again" >&2
    exit 1
  fi

  harness_settings
  say "restart opencode's background server to load it: opencode service restart"
fi

# ---- the Claude Code mod --------------------------------------------------------
# A folder marketplace whose plugin is read from this checkout itself (docs/09 §2,
# check 11): a pull and /reload-plugins load new code, with no reinstall. The mod
# needs no build: the shared code it carries is committed.
if [ "$DO_CLAUDE_MOD" = 1 ]; then
  # The mod is built against one Claude Code: its plugin API is early access.
  pinned="$(sed -n 's/.*"claudeCode": "\([^"]*\)".*/\1/p' "$REPO/harnesses/claude-code/package.json")"
  have="$(claude --version 2>/dev/null | awk '{print $1}' | head -n 1)"
  if [ "$have" != "$pinned" ]; then
    say "NOTE: the mod is built against Claude Code $pinned; this is Claude Code ${have:-of an unknown version}."
    say "      Run its tests before relying on it (docs/03 §3.20)."
  fi
  claude plugin marketplace add "$REPO/harnesses/claude-code" >/dev/null
  claude plugin install "$CLAUDE_PLUGIN" --scope user >/dev/null
  say "installed $CLAUDE_PLUGIN, read from $REPO/harnesses/claude-code/plugin"
  harness_settings
  say "sessions started from now on load it; /reload-plugins in a running one"
fi

# ---- autostart --------------------------------------------------------------
if [ "$DO_AUTOSTART" = 1 ]; then
  UNIT_DIR="$HOME/.config/systemd/user"
  mkdir -p "$UNIT_DIR"
  install -m 0644 "$REPO/scripts/systemd/vybelog-dolt.service" "$UNIT_DIR/"
  UNITS="vybelog-dolt.service"
  if [ -x "$BIN_DIR/vybelog-mcp" ]; then
    install -m 0644 "$REPO/scripts/systemd/vybelog-mcp.service" "$UNIT_DIR/"
    UNITS="$UNITS vybelog-mcp.service"
  fi
  systemctl --user daemon-reload
  # shellcheck disable=SC2086
  systemctl --user enable --now $UNITS
  say "enabled $UNITS"
  # User units start at login, not at boot. Without linger a headless or
  # SSH-first boot leaves the graph down until someone logs in on the seat.
  if [ "$(loginctl show-user "$USER" -p Linger --value 2>/dev/null)" != "yes" ]; then
    say "NOTE: linger is off, so these start at login rather than at boot."
    say "      Enable it with: loginctl enable-linger $USER"
  fi
fi

cat <<EOF

done. To bring the system up:

  ./scripts/dolt-bootstrap.sh start                 # the graph's database
  vybelog --dolt-url $VYBELOG_DOLT_URL seed --repo . --migrate   # first-time schema + seed
  vybelog-mcp --dolt-url $VYBELOG_DOLT_URL                # the MCP server, if installed

To give a project its own view of the graph (tagged writes, scoped reads):

  ./scripts/register-project.sh /path/to/project

To undo:
  scripts/install.sh is additive; restore ~/.claude/settings.json from the
  .vybelog-backup.* file beside it, and remove $BIN_DIR/vybelog*.
  The opencode plugin: scripts/install.sh --remove-opencode, then
  opencode service restart.
  The Claude Code mod: scripts/install.sh --remove-claude-mod.
EOF
