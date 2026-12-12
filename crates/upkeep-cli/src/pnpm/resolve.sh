# The image and store are approved by the operator. Repository inputs are data.
test "$(pnpm --version)" = 12.29.0
export XDG_CACHE_HOME=/tmp/cache
mkdir -p /tmp/cache/pnpm
cp -R /seed/cache/pnpm/v12 /tmp/cache/pnpm/
cp -R /work /tmp/project
cd /tmp/project
set -- install --offline --frozen-store --store-dir=/seed/store --ignore-scripts --ignore-pnpmfile
pnpm "$@" --lockfile-only --no-frozen-lockfile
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
