// Regenerate: NODE_PATH="$(npm root -g)/npm/node_modules" node crates/upkeep-config/tests/fixtures/npm-zero-bound-matrix.cjs > crates/upkeep-config/tests/fixtures/npm-zero-bound-matrix.tsv
const semver = require('semver');
if (require('semver/package.json').version !== '7.8.6') throw new Error('This fixture requires npm semver 7.8.6');
const versions = ['0.0.0-alpha', '0.0.0-beta', '0.0.0', '1.2.3-alpha', '1.2.3', '2.0.0-alpha', '2.0.0'];
const lows = ['>=0.0.0', '>=v0.0.0', '>= v0.0.0', '>=v0.0.0+build', '>=0.0', '>=v0.0', '0.0.0 - *', 'v0.0.0 - *', 'v0.0.0+build - *', 'v0.0.0 - 0.0.0-beta', '>=v0.0.0-alpha', '>=0.0.0-alpha', 'v0.0.0-alpha - *', '>=0.0.0+build'];
const tails = ['', ' || >=1.2.3-alpha', ' >=0.0.0-alpha', ' || 0.0.0-alpha', ' >=1.2.3-alpha', ' || *'];
for (const low of lows) for (const tail of tails) {
  const range = low + tail;
  const expected = semver.validRange(range) === null ? 'invalid' : versions.map(v => semver.satisfies(v, range) ? '1' : '0').join('');
  console.log(JSON.stringify(range) + '\t' + expected);
}
