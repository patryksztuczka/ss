#!/bin/sh
# Builds ss and renders one `ss preview` window on fixture data to a PNG.
# Headless: no window opens and nothing takes focus. The preview uses its own
# temp data folder. Native layers under the content (the HUD's glass, the
# window outline) are not in the picture.
#
#   scripts/capture-preview.sh OUTPUT.png settings [--scroll bottom]
#   scripts/capture-preview.sh OUTPUT.png onboarding --step shortcuts --failed
#   scripts/capture-preview.sh OUTPUT.png editor --rail -- --size 1280x800
#
# Flags after `--` are Rune's headless flags (--size WxH, --scale N, --at
# SECONDS, --script FILE.json, …). The picture is taken 1 s in, once entrance
# animations have finished, unless --at says otherwise.
set -eu

if [ "$#" -lt 2 ]; then
  echo "usage: $0 OUTPUT TARGET [PREVIEW OPTIONS...] [-- RUNE FLAGS...]" >&2
  exit 2
fi

output=$1
shift
case "$output" in
  /*) ;;
  *) output=$PWD/$output ;;
esac
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$root"
export PATH="$HOME/.cargo/bin:$PATH"
if [ "${SS_PREVIEW_SKIP_BUILD:-0}" != "1" ]; then
  cargo build --quiet
fi

rune_flags=0
at=0
for argument in "$@"; do
  case "$argument" in
    --) rune_flags=1 ;;
    --at) at=$rune_flags ;;
  esac
done
if [ "$rune_flags" = 0 ]; then
  set -- "$@" --
fi
if [ "$at" = 0 ]; then
  set -- "$@" --at 1
fi

mkdir -p "$(dirname -- "$output")"
"$root/target/debug/ss" preview "$@" --snap "$output"
echo "$output"
