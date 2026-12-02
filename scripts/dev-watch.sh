#!/usr/bin/env bash
# Rebuild dist and restart the tree-run backend when sources change.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

STAMP_DIR="${TMPDIR:-/tmp}"
BE_STAMP="$STAMP_DIR/codasaurus-dev-watch-backend.stamp"
FE_STAMP="$STAMP_DIR/codasaurus-dev-watch-frontend.stamp"

existing() {
  local path
  for path in "$@"; do [[ -e "$path" ]] && printf '%s\n' "$path"; done
}

scripts/dev.sh --services
[[ -f codasaurus-frontend/dist/index.html ]] || scripts/dev.sh --frontend
touch "$BE_STAMP" "$FE_STAMP"
scripts/dev.sh --backend

echo "Watching backend and frontend sources; Ctrl-C to stop watching."
while true; do
  be_paths=($(existing src migrations Cargo.toml Cargo.lock))
  fe_paths=($(existing codasaurus-frontend/src codasaurus-frontend/public \
                codasaurus-frontend/index.html codasaurus-frontend/package.json \
                codasaurus-frontend/package-lock.json codasaurus-frontend/vite.config.ts \
                codasaurus-frontend/tsconfig.app.json codasaurus-frontend/tsconfig.json \
                codasaurus-frontend/tsconfig.node.json))

  changed=0
  if (( ${#be_paths[@]} )) && find "${be_paths[@]}" -type f -newer "$BE_STAMP" -print -quit 2>/dev/null | grep -q .; then
    touch "$BE_STAMP"
    changed=1
  fi
  fe_changed=0
  if (( ${#fe_paths[@]} )) && find "${fe_paths[@]}" -type f -newer "$FE_STAMP" -print -quit 2>/dev/null | grep -q .; then
    touch "$FE_STAMP"
    fe_changed=1
  fi
  if (( changed || fe_changed )); then
    (( fe_changed )) && scripts/dev.sh --frontend
    scripts/dev.sh --backend
  fi
  sleep 2
done
