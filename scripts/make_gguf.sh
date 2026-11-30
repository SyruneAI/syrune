#!/usr/bin/env bash
# Turn the merged Mote-Code weights into the GGUF the desktop app downloads.
#
#   bash scripts/make_gguf.sh            # convert + quantise
#   bash scripts/make_gguf.sh --upload   # ...and publish to HuggingFace
#
# Why this exists: the app runs Mote through llama.cpp, which needs GGUF, and
# the HuggingFace repo holds safetensors. Nobody can run the local model until
# this has been run once and the result published.
#
# LFM3 is a hybrid conv/attention model. llama.cpp supports it (src/models/lfm3.cpp
# and conversion/lfm3.py), but the Python converter is the newer restructured
# tree, so a shallow clone of main is required rather than the packaged release.
set -euo pipefail

MODEL="${MODEL:-$HOME/mote/out/mote-1.7b-v16}"
OUT_DIR="${OUT_DIR:-$HOME/mote/gguf}"
QUANT="${QUANT:-Q4_K_M}"
REPO="${REPO:-SyruneAi/mote-code-1.7b-GGUF}"
NAME="mote-code-1.7b"
WORK="${WORK:-/tmp/llama.cpp-src}"
PY="${PY:-$HOME/mote/.venv/bin/python}"

say() { echo; echo "=== $(date '+%H:%M:%S') $* ==="; }

[ -d "$MODEL" ] || { echo "missing $MODEL"; exit 1; }
command -v llama-quantize >/dev/null || { echo "llama-quantize not found. brew install llama.cpp"; exit 1; }

say "fetch llama.cpp converter"
if [ ! -f "$WORK/conversion/lfm3.py" ]; then
  rm -rf "$WORK"
  git clone --depth 1 https://github.com/ggml-org/llama.cpp.git "$WORK"
fi
[ -f "$WORK/conversion/lfm3.py" ] || { echo "this llama.cpp has no LFM3 converter"; exit 1; }

say "python deps"
"$PY" -c "import gguf, sentencepiece, torch, transformers" 2>/dev/null || {
  echo "  installing gguf + sentencepiece"
  uv pip install --python "$PY" -q gguf sentencepiece protobuf
}

mkdir -p "$OUT_DIR"
F16="$OUT_DIR/$NAME-f16.gguf"
FINAL="$OUT_DIR/$NAME-$QUANT.gguf"

if [ -f "$F16" ]; then
  say "f16 already converted, skipping"
else
  say "convert safetensors -> gguf (f16)"
  HF_HUB_OFFLINE=1 PYTHONPATH="$WORK/gguf-py" "$PY" "$WORK/convert_hf_to_gguf.py" \
    "$MODEL" --outfile "$F16" --outtype f16
fi

if [ -f "$FINAL" ]; then
  say "$QUANT already exists, skipping"
else
  say "quantise -> $QUANT"
  llama-quantize "$F16" "$FINAL" "$QUANT"
fi

say "result"
ls -lh "$OUT_DIR"/*.gguf | awk '{print "  " $5 "\t" $9}'

if [ "${1:-}" = "--upload" ]; then
  say "upload -> $REPO"
  TOKEN="${HF_TOKEN:-}"
  [ -n "$TOKEN" ] || TOKEN=$(cat "$HOME/.cache/mote_hf_token")
  HTTPS_PROXY="${HTTPS_PROXY:-http://127.0.0.1:32768}" \
  HTTP_PROXY="${HTTP_PROXY:-http://127.0.0.1:32768}" \
  "$PY" - "$FINAL" "$REPO" "$TOKEN" "$NAME-$QUANT.gguf" <<'PY'
import sys
from huggingface_hub import HfApi, create_repo

path, repo, token, filename = sys.argv[1:5]
api = HfApi(token=token)
create_repo(repo, token=token, repo_type="model", exist_ok=True)
api.upload_file(
    path_or_fileobj=path, path_in_repo=filename, repo_id=repo, token=token,
    commit_message=f"Add {filename} for the Syrune desktop app",
)
print(f"  https://huggingface.co/{repo}/resolve/main/{filename}")
PY
fi

echo
echo "The app expects: $REPO / $NAME-$QUANT.gguf"
echo "If either name changes, update MODEL_REPO / MODEL_FILE in src-tauri/src/local.rs."
