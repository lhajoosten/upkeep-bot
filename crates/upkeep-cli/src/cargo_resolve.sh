# The immutable tool image and credential-free registry seed are operator-approved.
workspace="$1"
package="$2"
from="$3"
target="$4"
expected="$5"
cp -R /work /tmp/project
mkdir /tmp/cargo
cp -R /seed/registry /tmp/cargo/
export CARGO_HOME=/tmp/cargo CARGO_NET_OFFLINE=true CARGO_TERM_COLOR=never CARGO_REGISTRIES_CRATES_IO_PROTOCOL=sparse
actual=$(cd /tmp && cargo --version | cut -d' ' -f2)
test -z "$expected" || test "$actual" = "$expected"
export RUSTUP_TOOLCHAIN="$actual"
cd "/tmp/project/$workspace"
cargo update --offline --package "$package@$from" --precise "$target"
cargo fetch --offline --locked
test -f Cargo.lock && test ! -L Cargo.lock
cp Cargo.lock /tmp/verified.lock
cp "/work/$workspace/Cargo.lock" Cargo.lock
cd /tmp/project
diff -qr --no-dereference /work .
cat /tmp/verified.lock > /result.lock
