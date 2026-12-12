#!/bin/sh
# Render the localized ticket at 2x. Reuse the same browser session as build-og.sh.
set -eu
out=${1:?usage: scripts/demo/render-scenes.sh OUT_DIR}
here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$out"
out=$(cd "$out" && pwd)
browse() { agent-browser --headed --session candy "$@"; }

for lang in ${CANDY_DEMO_LANGS:-en ko ja}; do
  case "$lang" in
    en|ko|ja) ;;
    *) echo "Unsupported language: $lang" >&2; exit 1 ;;
  esac
  mkdir -p "$out/$lang"
  image="$out/$lang/Capri.png"
  browse set viewport 820 560 2 >/dev/null
  browse open "file://$here/scenes/ferry.html?lang=$lang" >/dev/null
  browse eval 'Promise.all([document.fonts.ready, document.images[0].decode()]).then(() => true)' >/dev/null
  browse screenshot "$image" >/dev/null
  browse eval "$(cat "$here/targets.js")" >"$out/$lang/targets.json"
  size=$(sips -g pixelWidth -g pixelHeight "$image" | awk '/pixel/ { printf "%s ", $2 }')
  [ "$size" = "1640 1120 " ] || { echo "error: $image is $size, expected 1640 1120" >&2; exit 1; }
  echo "rendered $image"
done
