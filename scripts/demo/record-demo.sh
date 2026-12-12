#!/bin/sh
# Render the inputs in the Candy browser session, then run the actual editor
# offscreen. No screen recording permission or global input events are needed.
set -eu
root=$(cd "$(dirname "$0")/../.." && pwd)
work=${1:-$root/.impeccable/review/demo}
if [ ! -d "$root/dist/Candy.app" ]; then
  echo "Run scripts/build-app.sh before recording the demo" >&2
  exit 1
fi
"$root/scripts/demo/render-scenes.sh" "$work"
for lang in ${CANDY_DEMO_LANGS:-en ko ja}; do
  "$root/scripts/demo/offscreen.sh" "$lang" "$work/$lang/Capri.png" \
    "$work/$lang/targets.json" "$work/$lang/frames"
done
