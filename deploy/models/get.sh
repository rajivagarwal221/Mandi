#!/usr/bin/env bash
# Downloads the language model for search by meaning (about 480 MB, free,
# Apache-2.0) to models/minilm, and checks that it is exactly the version
# Mandi was tested with. Safe to run again.
set -euo pipefail
cd "$(dirname "$0")/../.."
REPO=https://huggingface.co/sentence-transformers/paraphrase-multilingual-MiniLM-L12-v2/resolve/e8f8c211226b894fcb81acc59f3b34ba3efd5f42
DIR=models/minilm
mkdir -p "$DIR"
get() { # file, sha256
  if ! echo "$2  $DIR/$1" | sha256sum --check --status 2>/dev/null; then
    echo "downloading $1"
    curl -fL --retry 3 -o "$DIR/$1.part" "$REPO/$1"
    echo "$2  $DIR/$1.part" | sha256sum --check --status || { echo "$1 is not the expected file" >&2; exit 1; }
    mv "$DIR/$1.part" "$DIR/$1"
  fi
}
get config.json 6300193cb75e01cf80c96decef7187dfb33094d97cc1490b7ead6ff134476e4e
get tokenizer.json 2c3387be76557bd40970cec13153b3bbf80407865484b209e655e5e4729076b8
get model.safetensors eaa086f0ffee582aeb45b36e34cdd1fe2d6de2bef61f8a559a1bbc9bd955917b
echo "model ready in $DIR"
