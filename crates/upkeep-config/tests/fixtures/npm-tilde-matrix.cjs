// Regenerate: NODE_PATH="$(npm root -g)/npm/node_modules" node crates/upkeep-config/tests/fixtures/npm-tilde-matrix.cjs > crates/upkeep-config/tests/fixtures/npm-tilde-matrix.tsv
const semver = require('semver');
if (require('semver/package.json').version !== '7.8.6') throw new Error('This fixture requires npm semver 7.8.6');
const prefixes = ['~', '~>', '~=', '~>=', '~=>', '~>>', '~=='];
const separators = ['', ' ', '\t', '\ufeff', ' +foo ', ' +foo.bar ', '+foo '];
const operands = ['1.2.3', '=1.2.3', '==1.2.3', '>1.2.3', '>=1.2.3', '=>1.2.3', '>>1.2.3', 'v1.2.3', '*', '1.x', ''];
const versions = ['0.0.0', '1.0.0', '1.2.2', '1.2.3-alpha', '1.2.3', '1.2.9', '1.3.0', '2.0.0'];
const suffixes = ['', ' || >=2.0.0', ' >=2.0.0', ' || >= +foo >1.0.0'];
for (const prefix of prefixes) for (const sep of separators) for (const operand of operands) for (const suffix of suffixes) {
  const range = prefix + sep + operand + suffix;
  console.log(JSON.stringify(range) + '\t' + (semver.validRange(range) === null ? 'invalid' : versions.map(v => semver.satisfies(v, range) ? '1' : '0').join('')));
}
