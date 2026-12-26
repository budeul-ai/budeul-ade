#!/usr/bin/env bash
# Run with the verified build artifacts in the working directory.
set -euo pipefail
tag=${1:?expected vX.Y.Z}
[[ "$tag" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || exit 2
version=${tag#v}
prefix="budeul-ade-$version"
assets=("$prefix-macos-universal.dmg" "$prefix-linux-aarch64" "$prefix-linux-x86_64")
for file in "${assets[@]}"; do
  [[ -s "$file" && -f "$file" && ! -L "$file" ]] || { echo "Missing $file" >&2; exit 1; }
done
sha256sum "${assets[@]}" >SHA256SUMS
sha256sum --check SHA256SUMS
if [[ ${DRY_RUN:-0} == 1 ]]; then exit 0; fi
: "${GH_REPO:?}" "${GH_TOKEN:?}" "${RELEASE_COMMIT:?}"
[[ "$RELEASE_COMMIT" =~ ^[0-9a-f]{40}$ ]] || exit 2
# Resolve annotated tags to the actual commit as well.
actual=$(gh api "repos/$GH_REPO/commits/$tag" --jq .sha)
[[ "$actual" == "$RELEASE_COMMIT" ]] || { echo 'Release tag moved' >&2; exit 1; }
assets+=(SHA256SUMS)
if info=$(gh release view "$tag" --json isDraft,assets); then
  draft=$(jq -r .isDraft <<<"$info")
else
  gh release create "$tag" --draft --verify-tag --generate-notes --title "budeul ADE $tag" \
    --notes "${RELEASE_NOTE:-See SHA256SUMS for the macOS DMG and headless Linux binaries.}"
  draft=true
fi
if [[ "$draft" == true ]]; then
  gh release upload "$tag" "${assets[@]}" --clobber
else
  # An operator may have already published an empty release from the GitHub UI.
  # Never overwrite a published asset on a retry.
  present=0
  for file in "${assets[@]}"; do
    if jq -e --arg file "$file" 'any(.assets[]; .name == $file and .size > 0)' <<<"$info" >/dev/null; then
      present=$((present+1))
    fi
  done
  case "$present" in
    0) gh release upload "$tag" "${assets[@]}" ;;
    4) echo "Release already has all assets. Verifying published checksums." ;;
    *) echo 'Incomplete published release. Refusing to mix separate builds.' >&2; exit 1 ;;
  esac
fi
# A fresh download catches truncated uploads before publishing a draft.
verify=$(mktemp -d)
trap 'rm -r -- "$verify"' EXIT
for file in "${assets[@]}"; do
  gh release download "$tag" --pattern "$file" --dir "$verify"
done
(
  cd "$verify"
  sha256sum "${assets[@]:0:3}" | cmp - SHA256SUMS
)
if [[ "$draft" == true ]]; then
  cmp SHA256SUMS "$verify/SHA256SUMS"
  gh release edit "$tag" --draft=false
fi
