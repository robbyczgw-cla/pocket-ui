#!/bin/sh
# Fail-closed STORAGE grow-check gate sourced by scripts/image/check-h700.sh and scripts/image/check.sh.
# Computes this image's canonical STORAGE SHA-256 (partition table, ext4 superblock, and every entry
# with only NAME=<image_hostname(model)> normalized). Skips the redundant grow-check.sh ONLY when:
#   - FORCE_PER_MODEL_GROW is not 1,
#   - POCKET_GROW_CHECK_REF_SHA256 is a valid 64-hex digest,
#   - POCKET_GROW_CHECK_REF_MODEL is a valid sibling model name different from MODEL, and
#   - this image's freshly computed canonical STORAGE SHA-256 equals POCKET_GROW_CHECK_REF_SHA256.
# Any deviation, missing tool, parse error, or mismatch automatically falls back to full grow-check.sh.

run_storage_grow_check() {
  _gc_img=$1
  _gc_p2=$2
  _gc_dir=$3
  _gc_family=$4
  _gc_version=$5
  _gc_model=$6
  _gc_lists=$7
  _gc_repo=${IMAGE_REPO:-/repo}

  CUR_STORAGE_SHA256=
  _gc_err=
  _gc_p2_start_arg=
  if [ -n "${P2_START:-}" ]; then
    _gc_p2_start_arg="--p2-start $P2_START"
  fi
  # shellcheck disable=SC2086
  if _gc_out=$(python3 -I "$_gc_repo/scripts/image/storage-fingerprint.py" fingerprint \
      --img "$_gc_img" --p2 "$_gc_p2" --storage-dir "$_gc_dir" \
      --family "$_gc_family" --version "$_gc_version" --model "$_gc_model" \
      $_gc_p2_start_arg --print-sha256 2>"$_gc_lists/storage-fp.err"); then
    if printf '%s\n' "$_gc_out" | grep -Eq '^[0-9a-f]{64}$'; then
      CUR_STORAGE_SHA256=$_gc_out
      echo "STORAGE canonical sha256: $CUR_STORAGE_SHA256"
    else
      _gc_err="unexpected fingerprint output"
    fi
  else
    _gc_err=$(head -n 1 "$_gc_lists/storage-fp.err" 2>/dev/null || echo "fingerprint failed")
  fi

  _gc_ref_sha=${POCKET_GROW_CHECK_REF_SHA256:-}
  _gc_ref_model=${POCKET_GROW_CHECK_REF_MODEL:-}
  _gc_reused=0
  if [ "${FORCE_PER_MODEL_GROW:-0}" != 1 ] && [ -n "$_gc_ref_sha" ]; then
    if [ -z "$_gc_ref_model" ] || [ "$_gc_ref_model" = "$_gc_model" ] \
       || ! printf '%s\n' "$_gc_ref_model" | grep -Eq '^[a-z0-9-]+$' \
       || ! printf '%s\n' "$_gc_ref_sha" | grep -Eq '^[0-9a-f]{64}$'; then
      echo "note ignoring invalid POCKET_GROW_CHECK_REF metadata -> falling back to full per-model grow-check"
    elif [ -z "$CUR_STORAGE_SHA256" ]; then
      echo "note canonical STORAGE fingerprint unavailable (${_gc_err:-unknown}) -> falling back to full per-model grow-check"
    elif [ "$CUR_STORAGE_SHA256" = "$_gc_ref_sha" ]; then
      echo "ok   STORAGE survives the first boot's resize on any card, verified via $_gc_ref_model canonical sha256 $CUR_STORAGE_SHA256 (grow-check.sh)"
      _gc_reused=1
    else
      echo "note STORAGE canonical sha256 differs from $_gc_ref_model (got $CUR_STORAGE_SHA256, ref $_gc_ref_sha) -> falling back to full per-model grow-check"
    fi
  fi

  if [ "$_gc_reused" != 1 ]; then
    check "STORAGE survives the first boot's resize on any card, 8 GB to 2 TB (grow-check.sh)" \
      'P2_START=$P2_START sh "$_gc_repo/scripts/image/grow-check.sh" "$_gc_p2"'
  fi
}
