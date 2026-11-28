// Regenerate: NODE_PATH="$(npm root -g)/npm/node_modules" node crates/upkeep-config/tests/fixtures/npm-comparator-matrix.cjs > crates/upkeep-config/tests/fixtures/npm-comparator-matrix.tsv
const semver = require('semver');
if (require('semver/package.json').version !== '7.8.6') throw new Error('This fixture requires npm semver 7.8.6');
const prefixes = ['', 'v', 'vv', '=', '=v', 'v=', '=='];
const partials = ['1', '1.2', '1.2.3', '1.2.3-alpha', '1.x', '*'];
const versions = ['0.0.0', '1.0.0', '1.2.2', '1.2.3-alpha', '1.2.3', '1.2.9', '1.3.0', '2.0.0'];
const endpoints = prefixes.flatMap(prefix => partials.map(partial => prefix + partial));
const ranges = new Set();
for (const op of ['', '>', '>=', '<', '<=', '=', '~', '^']) for (const endpoint of endpoints) ranges.add(op + endpoint);
for (const left of endpoints) for (const right of endpoints) ranges.add(`${left} - ${right}`);
for (const n of [1, 2, 8, 20, 30]) ranges.add('1.2.3||'.repeat(n) + '2.1.5');
for (const range of ranges) {
  const expected = semver.validRange(range) === null ? 'invalid' : versions.map(v => semver.satisfies(v, range) ? '1' : '0').join('');
  console.log(JSON.stringify(range) + '\t' + expected);
}
