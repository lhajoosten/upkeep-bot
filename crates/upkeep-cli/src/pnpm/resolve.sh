# The image and store are approved by the operator. Repository inputs are data.
version="$1"
importer="${2-}"
selector="${3-}"
test "$(pnpm --version)" = "$version"
layout="v${version%%.*}"
export XDG_CACHE_HOME=/tmp/cache
mkdir -p /tmp/cache/pnpm
cp -R "/seed/cache/pnpm/$layout" /tmp/cache/pnpm/
# pnpm verifies its own content-hash and policy-bound online records.
if test -f /seed/cache/pnpm/lockfile-verified.jsonl; then
    cp /seed/cache/pnpm/lockfile-verified.jsonl /tmp/cache/pnpm/
fi
cp -R /work /tmp/project
cd /tmp/project
set -- install --offline --frozen-store --store-dir=/seed/store --ignore-scripts --ignore-pnpmfile --config.trust-lockfile=false
if test -n "$selector"; then
    (cd "/tmp/project/$importer" && pnpm update --no-save --lockfile-only --offline --config.frozen-store=true --store-dir=/seed/store --ignore-scripts --ignore-pnpmfile --config.trust-lockfile=false -- "$selector")
else
    pnpm "$@" --lockfile-only --no-frozen-lockfile
fi
test -f pnpm-lock.yaml && test ! -L pnpm-lock.yaml
cp pnpm-lock.yaml /tmp/verified.lock
cp /work/pnpm-lock.yaml pnpm-lock.yaml
diff -qr --no-dereference /work .
cp /tmp/verified.lock pnpm-lock.yaml
pnpm "$@" --frozen-lockfile
cmp /tmp/verified.lock pnpm-lock.yaml
cp /work/pnpm-lock.yaml pnpm-lock.yaml
diff -qr --no-dereference --exclude=node_modules /work .
cat /tmp/verified.lock > /result.lock
