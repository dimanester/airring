#!/usr/bin/env bash
# Cargo runner for x86_64-pc-windows-gnu: copies the built .exe to a Windows-side
# scratch dir (%TEMP%\airring-dev, so it runs from a real NTFS path rather than
# \\wsl.localhost) and executes it through WSL interop, forwarding args, stdio
# and the exit code. Override the dir with AIRRING_WIN_DEV (a WSL path).
#
# By default every run gets its own run-<pid> folder, deleted afterwards.
# AIRRING_WIN_FIXED=1 runs from %TEMP%\airring-dev\fixed instead (kept, one
# run at a time): Windows lists every desktop app that used location-gated
# Wi-Fi APIs under Settings > Privacy > Location, by full path, so host tests
# use one stable path and do not leave a trail of per-run entries.
#
# Every AIRRING_* variable of the caller reaches the Windows process (WSLENV
# is extended below); skipped host tests print "SKIP <test>: <why>".
set -euo pipefail
exe="$1"; shift
if [[ -z "${AIRRING_WIN_DEV:-}" ]]; then
  # An interop call can fail for a moment; under `set -e` a failed lookup
  # would end the script with code 1 and no message (one candidate for the
  # M5 test exes that "exited abnormally" with no output). Retry, then say
  # why.
  wintemp=""
  for try in 1 2 3; do
    wintemp="$(cd /mnt/c && cmd.exe /c 'echo %TEMP%' 2>/dev/null | tr -d '\r')" || true
    [[ -n "$wintemp" ]] && break
    sleep 0.5
  done
  if [[ -z "$wintemp" ]]; then
    echo "[winrun] could not read %TEMP% through WSL interop" >&2
    exit 1
  fi
  AIRRING_WIN_DEV="$(wslpath -u "$wintemp")/airring-dev"
fi
if [[ -n "${AIRRING_WIN_FIXED:-}" ]]; then
  dir="$AIRRING_WIN_DEV/fixed"
  mkdir -p "$dir"
  exec 9>"$AIRRING_WIN_DEV/fixed.lock"
  flock 9
  keep=1
else
  dir="$AIRRING_WIN_DEV/run-$$"
  mkdir -p "$dir"
  keep=0
fi
# WSL interop hands a Windows process only the variables WSLENV lists, so
# forward every AIRRING_* variable (AIRRING_NET_TESTS, AIRRING_EXCLUDE,
# ...): without this a host test opted in from WSL silently ran as skipped.
# Values pass unchanged (no path translation).
while IFS= read -r var; do
  case ":${WSLENV:-}:" in
    *":$var:"* | *":$var/"*) ;;
    *) WSLENV="${WSLENV:+$WSLENV:}$var" ;;
  esac
done < <(compgen -e | grep '^AIRRING_' || true)
export WSLENV
# Copying over an exe that Windows still holds (a previous run exiting, an
# antivirus scan of the fresh copy) can fail for a moment: retry briefly.
for try in 1 2 3 4 5; do
  if cp "$exe" "$dir/" 2>/dev/null; then
    break
  fi
  if ((try == 5)); then
    cp "$exe" "$dir/"
  fi
  sleep 0.5
done
cd "$dir"
set +e
"./$(basename "$exe")" "$@"
code=$?
set -e
# A failing exe that printed nothing (M2: a1_neighbors once exited 1 with no
# output) is at least named.
if ((code != 0)); then
  echo "[winrun] $(basename "$exe") exited with code $code" >&2
fi
cd /
if ((keep == 0)); then
  rm -rf "$dir" 2>/dev/null || true
fi
exit $code
