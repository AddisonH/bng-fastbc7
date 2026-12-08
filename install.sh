#!/usr/bin/env bash
# Installs bng-tune: adds its library to BeamNG.drive's Steam launch options and its UI mod to
# the game's mods folder.
#
#   curl -fsSL https://raw.githubusercontent.com/AddisonH/bng-tune/master/install.sh | bash
#
# Options: --uninstall, --yes (don't ask before closing Steam), --no-restart (leave Steam closed).
# Run from an extracted release folder, it installs the files next to it instead of downloading
# the latest release.
set -euo pipefail

REPO=AddisonH/bng-tune
APPID=284160 # BeamNG.drive
LIB=libbng_tune.so
MOD=bng_tune.zip
# Steam expands $HOME and $LD_PRELOAD itself when it starts the game; keep them literal here.
# shellcheck disable=SC2016
OPTION='LD_PRELOAD=$HOME/.local/share/bng-tune/libbng_tune.so:$LD_PRELOAD'

action=install yes=0 restart=1
for arg in "$@"; do
  case $arg in
    --uninstall) action=uninstall ;;
    --yes | -y) yes=1 ;;
    --no-restart) restart=0 ;;
    -h | --help) sed -n '2,10p' "$0" 2>/dev/null | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "unknown option: $arg" >&2; exit 2 ;;
  esac
done

say() { printf '\033[1m%s\033[0m\n' "$*"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }

command -v python3 >/dev/null || die "python3 is needed to edit Steam's settings"
[ "$(uname -m)" = x86_64 ] || die "only x86_64 is supported"

# Find Steam: native first, then Flatpak. Inside Flatpak Steam, $HOME is the app's own folder,
# so the library goes under that folder for $HOME in the launch option to point at it.
steam_root='' steam_home=''
for root in "$HOME/.local/share/Steam" "$HOME/.steam/steam" "$HOME/.var/app/com.valvesoftware.Steam/.local/share/Steam"; do
  if [ -d "$root/userdata" ]; then
    steam_root=$(readlink -f "$root")
    case $steam_root in
      "$HOME"/.var/app/com.valvesoftware.Steam/*) steam_home=$HOME/.var/app/com.valvesoftware.Steam ;;
      *) steam_home=$HOME ;;
    esac
    break
  fi
done
[ -n "$steam_root" ] || die "Steam not found (looked in ~/.local/share/Steam, ~/.steam/steam and Flatpak)"
dest=$steam_home/.local/share/bng-tune
old_dest=$steam_home/.local/share/bng-fastbc7 # before the rename to bng-tune
mods=$steam_home/.local/share/BeamNG/BeamNG.drive/current/mods

shopt -s nullglob
configs=("$steam_root"/userdata/*/config/localconfig.vdf)
shopt -u nullglob
[ ${#configs[@]} -gt 0 ] || die "no Steam user settings found in $steam_root/userdata; start Steam and log in once first"

# Python helper: edits the launch options in localconfig.vdf. Refuses to write any file it cannot
# parse and reproduce byte for byte, so it never mangles Steam's settings.
vdf_tool=$(mktemp)
trap 'rm -f "$vdf_tool"' EXIT # replaced by cleanup below
cat > "$vdf_tool" <<'PY'
import os, re, sys

def tokenize(text):
    i, n = 0, len(text)
    while i < n:
        c = text[i]
        if c in " \t\r\n":
            i += 1
        elif c in "{}":
            yield c
            i += 1
        elif c == '"':
            j = i + 1
            while j < n and text[j] != '"':
                j += 2 if text[j] == "\\" else 1
            if j >= n:
                raise ValueError("unterminated string")
            yield ("s", text[i + 1:j])
            i = j + 1
        elif text.startswith("//", i):
            raise ValueError("comments are not supported")
        else:
            raise ValueError(f"unexpected character {c!r} at offset {i}")

def parse(text):
    tokens = list(tokenize(text))
    pos = 0
    def block(top):
        nonlocal pos
        items = []
        while pos < len(tokens):
            t = tokens[pos]
            if t == "}":
                if top:
                    raise ValueError("unbalanced }")
                pos += 1
                return items
            if t == "{" or t[0] != "s":
                raise ValueError("expected a key")
            key = t[1]
            pos += 1
            if pos >= len(tokens):
                raise ValueError("key without value")
            v = tokens[pos]
            pos += 1
            if v == "{":
                items.append([key, block(False)])
            elif v == "}":
                raise ValueError("key without value")
            else:
                items.append([key, v[1]])
        if not top:
            raise ValueError("missing }")
        return items
    return block(True)

def dump(items, depth=0):
    out = []
    tab = "\t" * depth
    for key, value in items:
        if isinstance(value, list):
            out.append(f'{tab}"{key}"\n{tab}{{\n{dump(value, depth + 1)}{tab}}}\n')
        else:
            out.append(f'{tab}"{key}"\t\t"{value}"\n')
    return "".join(out)

def child(items, key, create):
    for item in items:
        if item[0].lower() == key.lower() and isinstance(item[1], list):
            return item[1]
    if not create:
        return None
    new = [key, []]
    items.append(new)
    return new[1]

def unescape(s):
    return re.sub(r"\\(.)", r"\1", s)

def escape(s):
    return s.replace("\\", "\\\\").replace('"', '\\"')

PRELOAD = re.compile(r"(?<!\S)LD_PRELOAD=(\S*)(\s*)")
OURS = re.compile(r"libbng_(fastbc7|tune)\.so$")

def edit_preload(options, ours):
    """Drops our library from every LD_PRELOAD= value, keeping the other entries, and puts `ours`
    first in the first one. Returns the new options and whether there was an LD_PRELOAD=."""
    found = False
    def edit(m):
        nonlocal found
        entries = [e for e in m.group(1).split(":") if e and not OURS.search(e)]
        if ours and not found:
            entries.insert(0, ours)
        found = True
        if entries in ([], ["$LD_PRELOAD"]):
            return ""
        return "LD_PRELOAD=" + ":".join(entries) + m.group(2)
    return PRELOAD.sub(edit, options).strip(), found

def add(options, option):
    new, found = edit_preload(options, option.removeprefix("LD_PRELOAD=").split(":")[0])
    if found:
        return new
    if not options.strip():
        return f"{option} %command%"
    if "%command%" in options:
        # Put it first: it then applies to any wrapper too (e.g. gamemoderun %command%).
        return f"{option} {options.strip()}"
    # Without %command%, Steam appends the options to the game's command line.
    return f"{option} %command% {options.strip()}"

def remove(options):
    new, _ = edit_preload(options, None)
    return "" if new == "%command%" else new

def find(items, key):
    """Depth-first search for a section with this key (case-insensitive)."""
    for k, v in items:
        if isinstance(v, list):
            if k.lower() == key.lower():
                return v
            found = find(v, key)
            if found is not None:
                return found
    return None

def compat(path, appid):
    """Exit 0 if config.vdf forces a compatibility tool (Proton) for the app."""
    with open(path, encoding="utf-8", newline="") as f:
        tree = parse(f.read())
    mapping = find(tree, "CompatToolMapping") or []
    app = child(mapping, appid, False) or []
    name = next((v for k, v in app if k == "name" and not isinstance(v, list)), "")
    sys.exit(0 if name else 1)

def main():
    if sys.argv[1] == "compat":
        compat(sys.argv[2], sys.argv[3])
    mode, path, appid, option = sys.argv[1:5]
    with open(path, encoding="utf-8", newline="") as f:
        text = f.read()
    tree = parse(text)
    if dump(tree) != text:
        raise ValueError("file layout not recognised; not touching it")
    steam = child(child(child(child(tree, "UserLocalConfigStore", False) or [], "Software", False) or [], "Valve", False) or [], "Steam", False)
    if steam is None:
        raise ValueError("no Software/Valve/Steam section")
    apps = child(steam, "apps", mode == "add")
    app = child(apps, appid, mode == "add") if apps is not None else None
    if app is None:
        print("unchanged (BeamNG.drive has no settings here)")
        return
    entry = next((it for it in app if it[0] == "LaunchOptions" and not isinstance(it[1], list)), None)
    old = unescape(entry[1]) if entry else ""
    new = add(old, option) if mode == "add" else remove(old)
    if new == old:
        print(f"unchanged: {old or '(empty)'}")
        return
    if entry:
        entry[1] = escape(new)
    else:
        app.append(["LaunchOptions", escape(new)])
    tmp = path + ".bng-tune.tmp"
    with open(tmp, "w", encoding="utf-8", newline="") as f:
        f.write(dump(tree))
    os.replace(tmp, path)
    print(f"was: {old or '(empty)'}")
    print(f"now: {new or '(empty)'}")

try:
    main()
except ValueError as e:
    print(f"error: {e}", file=sys.stderr)
    sys.exit(1)
PY

# Dry run against copies first, so a problem shows up before Steam is closed.
for cfg in "${configs[@]}"; do
  copy=$(mktemp)
  cp "$cfg" "$copy"
  if ! python3 "$vdf_tool" "$([ $action = install ] && echo add || echo remove)" "$copy" "$APPID" "$OPTION" >/dev/null; then
    rm -f "$copy"
    die "cannot update $cfg; nothing was changed"
  fi
  rm -f "$copy"
done

# Warn if BeamNG is set to run through Proton: the hook only works with the native Linux build.
if [ $action = install ] && python3 "$vdf_tool" compat "$steam_root/config/config.vdf" "$APPID" 2>/dev/null; then
  say "Warning: BeamNG.drive is set to run with Proton (Properties > Compatibility)."
  echo "bng-tune only works with the native Linux version; untick 'Force the use of a specific"
  echo "Steam Play compatibility tool' for it to take effect."
fi

# Get the library.
if [ $action = install ]; then
  here=$(dirname "$(readlink -f "${BASH_SOURCE[0]:-/dev/null}")" 2>/dev/null || true)
  work=$(mktemp -d)
  trap 'rm -f "$vdf_tool"; rm -rf "$work"' EXIT # replaced by cleanup below
  if [ -n "$here" ] && [ -f "$here/$LIB" ] && [ -f "$here/$MOD" ]; then
    say "Using the files in $here"
    cp "$here/$LIB" "$here/$MOD" "$work/"
  else
    say "Downloading the latest release"
    api=$(curl -fsSL "https://api.github.com/repos/$REPO/releases/latest") || die "cannot reach GitHub"
    url=$(printf '%s' "$api" | python3 -c 'import json,sys; print(next(a["browser_download_url"] for a in json.load(sys.stdin)["assets"] if a["name"].endswith("-x86_64-linux.tar.gz")))') ||
      die "no Linux build in the latest release"
    name=${url##*/}
    curl -fsSL -o "$work/$name" "$url" || die "download failed: $url"
    curl -fsSL -o "$work/$name.sha256" "$url.sha256" || die "download failed: $url.sha256"
    (cd "$work" && sha256sum -c --quiet "$name.sha256") || die "checksum mismatch for $name"
    tar -xzf "$work/$name" -C "$work" --strip-components=1
    [ -f "$work/$LIB" ] && [ -f "$work/$MOD" ] || die "$LIB or $MOD missing from $name"
  fi
fi

# Steam rewrites localconfig.vdf when it exits, so it has to be closed while we edit it.
# In SteamOS Game Mode, Steam runs as steam-launcher.service and the session restarts it at once
# (Upholds=); a runtime mask (gone after a reboot) holds it off until we are done.
steam_running() { pgrep -x steam >/dev/null || pgrep -x steamwebhelper >/dev/null; }
launcher=0 masked=0 closed=0
if systemctl --user is-active --quiet steam-launcher.service 2>/dev/null; then launcher=1; fi

start_steam() {
  if [ $masked = 1 ]; then
    systemctl --user unmask --runtime steam-launcher.service >/dev/null 2>&1 || true
    masked=0
  fi
  if [ $closed = 1 ] && [ $restart = 1 ]; then
    say "Starting Steam"
    if [ $launcher = 1 ]; then
      systemctl --user start steam-launcher.service
    else
      setsid steam >/dev/null 2>&1 < /dev/null &
    fi
  fi
  closed=0
}
cleanup() { start_steam; rm -f "$vdf_tool"; rm -rf "${work:-}"; }
trap cleanup EXIT

if steam_running; then
  if pgrep -x BeamNG.drive.x6 >/dev/null; then die "BeamNG.drive is running; quit it first"; fi
  if [ $yes = 0 ]; then
    if [ ! -r /dev/tty ]; then die "Steam is running; close it first, or run with --yes to let this script close it"; fi
    printf 'Steam needs to close while its settings are changed%s. Continue? [y/N] ' \
      "$([ $restart = 1 ] && echo ', then it will start again' || true)"
    read -r reply < /dev/tty
    case $reply in y | Y | yes | YES) ;; *) die "cancelled; nothing was changed" ;; esac
  fi
  say "Closing Steam"
  closed=1
  if [ $launcher = 1 ]; then
    systemctl --user mask --runtime steam-launcher.service >/dev/null 2>&1
    masked=1
    # What the unit's own ExecStop does: the wrapper does not forward signals, so signal its child.
    main=$(systemctl --user show -p MainPID --value steam-launcher.service)
    kill -TERM $(pgrep -P "$main" || echo "$main") 2>/dev/null || true
  else
    steam -shutdown >/dev/null 2>&1 || true
  fi
  for _ in $(seq 60); do steam_running || break; sleep 1; done
  steam_running && die "Steam did not close; close it and run this again"
fi

if [ $action = install ]; then
  mkdir -p "$dest"
  install -m 755 "$work/$LIB" "$dest/$LIB"
  say "Installed $dest/$LIB"
  if [ -d "$mods" ]; then
    install -m 644 "$work/$MOD" "$mods/$MOD"
    say "Installed $mods/$MOD"
  else
    say "Start BeamNG.drive once and run this again to add the UI mod ($mods does not exist yet)"
  fi
fi

stamp=$(date +%Y%m%d-%H%M%S)
for cfg in "${configs[@]}"; do
  say "Launch options in ${cfg#"$steam_root"/}"
  cp -p "$cfg" "$cfg.bak-bng-tune-$stamp"
  python3 "$vdf_tool" "$([ $action = install ] && echo add || echo remove)" "$cfg" "$APPID" "$OPTION" | sed 's/^/  /'
done

if [ $action = uninstall ]; then
  rm -rf "$dest"
  say "Removed $dest"
  if [ -f "$mods/$MOD" ]; then
    rm -f "$mods/$MOD"
    say "Removed $mods/$MOD"
  fi
fi
if [ -d "$old_dest" ]; then
  rm -rf "$old_dest"
  say "Removed the old bng-fastbc7 install in $old_dest"
fi

start_steam

if [ $action = install ]; then
  say "Done. Start BeamNG.drive; ~/.cache/bng-tune/events.log shows what it did."
else
  say "bng-tune removed."
fi
