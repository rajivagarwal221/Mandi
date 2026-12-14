#!/usr/bin/env bash
# One-time Garage setup: cluster layout, the access key from .env, and the
# images bucket. Safe to run again: every step skips work already done.
# Run from the repo root after:
#   docker compose -f deploy/compose.yaml --env-file .env --profile core --profile catalog up -d --wait
set -euo pipefail

# Git Bash on Windows rewrites "/garage" into a Windows path without this.
export MSYS_NO_PATHCONV=1

set -a
# shellcheck disable=SC1091
. ./.env
set +a

garage() {
  docker compose -f deploy/compose.yaml --env-file .env exec -T garage /garage "$@" 2>/dev/null
}

# 1. Layout: give this single node a role if it has none yet.
if garage layout show | grep -q "No nodes currently have a role"; then
  node_id=$(garage node id -q | cut -d@ -f1)
  garage layout assign -z dc1 -c 1G "${node_id:0:16}" >/dev/null
  version=$(garage layout show | sed -n 's/.*apply --version \([0-9]*\).*/\1/p' | head -n1)
  garage layout apply --version "${version:-1}" >/dev/null
  echo "garage: layout applied"
else
  echo "garage: layout already applied"
fi

# 2. Access key from .env.
if garage key info "$S3_ACCESS_KEY_ID" >/dev/null; then
  echo "garage: key already present"
else
  garage key import --yes -n mandi "$S3_ACCESS_KEY_ID" "$S3_SECRET_ACCESS_KEY" >/dev/null
  echo "garage: key imported"
fi

# 3. Bucket, and the key's rights on it.
if garage bucket info "$S3_BUCKET" >/dev/null; then
  echo "garage: bucket $S3_BUCKET already exists"
else
  garage bucket create "$S3_BUCKET" >/dev/null
  echo "garage: bucket $S3_BUCKET created"
fi
garage bucket allow --read --write --owner "$S3_BUCKET" --key "$S3_ACCESS_KEY_ID" >/dev/null
echo "garage: ready"
