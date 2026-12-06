#!/usr/bin/env bash
# Assemble the 26.3 stack without logging in or starting either service.
set -euo pipefail
cd "$(dirname "$0")/.."
root=$PWD
mkdir -p deps
stage=$(mktemp -d "$root/deps/.setup-XXXXXX")
trap 'rm -rf "$stage"' EXIT

# Check out the first (integration) branch, then merge the narrower PRs in order.
# Pin head IDs so a force-push cannot silently change the protocol used by the bot.
checkout() {
  local name=$1
  shift
  local target="deps/$name" pair pr sha
  local upstream="https://github.com/PrismarineJS/$name.git"
  if [[ -d "$target" ]]; then
    if [[ -f "$target/.git/spectators-prs" && $(cat "$target/.git/spectators-prs") == "$*" ]]; then
      return
    fi
    echo "$target is an existing checkout. Move it aside before rebuilding." >&2
    exit 1
  fi
  local repo="$stage/$name"
  git init --quiet "$repo"
  # no background gc/maintenance: an auto-gc after a merge rewrote .git/shallow under the next fetch
  # ("fatal: shallow file has changed since we read it")
  git -C "$repo" config gc.auto 0
  git -C "$repo" config gc.autoDetach false
  git -C "$repo" config maintenance.auto false
  for pair in "$@"; do
    pr=${pair%:*}
    sha=${pair#*:}
    git -C "$repo" -c remote.origin.url="$upstream" fetch --quiet --depth=100 origin "pull/$pr/head"
    if [[ $(git -C "$repo" rev-parse FETCH_HEAD) != "$sha" ]]; then
      git -C "$repo" fetch --quiet --depth=100 "$upstream" "$sha"
    fi
    if git -C "$repo" rev-parse --verify HEAD >/dev/null 2>&1; then
      git -C "$repo" -c user.name='Local dependency build' -c user.email='local' \
        -c commit.gpgsign=false -c rerere.enabled=false merge -Xignore-space-at-eol --no-edit "$sha"
    else
      git -C "$repo" checkout --quiet --detach "$sha"
    fi
  done
  if [[ "$name" == mineflayer ]]; then
    git -C "$repo" apply "$root/patches/mineflayer-digging-enchants.patch"
  fi
  echo "$*" > "$repo/.git/spectators-prs"
  mv "$repo" "$target"
}

checkout minecraft-data \
  1345:312f3cada17a7d9e2e1a1834fe26f17296163096 \
  1346:544fbd2edf9dd6db03039da57422d81978bce726 \
  1348:d94e06a1067d6b3c33fe6a70ccd91f60d3e5ff4d \
  1353:440b6bb0f126e9459d125abef6e90dc8c59cb05e \
  1354:07fa80d8775507afa93fc7dd2690f5283fa88ca2
checkout node-minecraft-protocol 1553:3473413d32ee09af55aa77579000391be3bb9753
checkout mineflayer \
  4206:ad4af12611fd55309bb387b2b416212bffb0eddf \
  4245:a265a764ce545f63a3b9f69fefa9e0f53e9512e8 \
  4257:01f2d618fbf06d64b535c622b7d9d0e9e3465dc1
checkout prismarine-chunk 347:a96fd7050163b5ae3cbce240deab453a03cd3bc2

# ci reinstalls the locked tree and removes old links without modifying their targets.
npm ci --no-audit --no-fund
for name in minecraft-protocol mineflayer prismarine-chunk; do
  source=$name
  if [[ "$name" == minecraft-protocol ]]; then source=node-minecraft-protocol; fi
  rm -rf "node_modules/$name"
  ln -s "../deps/$source" "node_modules/$name"
done
rm -rf node_modules/minecraft-data/minecraft-data
ln -s ../../deps/minecraft-data node_modules/minecraft-data/minecraft-data
(cd node_modules/minecraft-data && node bin/generate_data.js)
node scripts/patch-physics.js

mkdir -p deps/viewer
cp packaging/viewer/package*.json deps/viewer/
npm ci --prefix deps/viewer --no-audit --no-fund
node scripts/check-deps.js
node scripts/configure.js
