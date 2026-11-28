// Regenerate the npm-semver reference rows in exceptions.rs:
// NODE_PATH="$(npm root -g)/npm/node_modules" node crates/upkeep-config/tests/fixtures/npm-range-matrix.cjs
// This is an optional development comparison, never a runtime dependency.
const semver = require('semver');
const versions = ['0.0.0', '0.0.3', '0.0.4', '0.2.5', '1.0.0-alpha', '1.0.0-beta', '1.0.0', '1.2.0', '1.2.3-beta.2', '1.2.3', '1.3.0-beta.1', '1.9.0', '2.0.0-alpha', '2.0.0', '2.3.9', '3.0.0'];
const ranges = ['*', '1.2.x', '>1', '>=1', '<2', '<=1.2', '^0.0.3', '^0.2', '~1', '1.2 - 2.3', '>=1.2.3-beta.1 <2', '>=1.0.0 <1.0.0', '<0.0.0-0', '1.2.3+07', '>=1.0.0-beta <1.0.0 || >=2.0.0'];
const comparatorVersions = ['0.0.0', '0.0.1', '0.1.0', '1.0.0-alpha', '1.0.0', '1.2.0-alpha', '1.2.0', '1.2.3-alpha', '1.2.3-beta', '1.2.3', '1.2.4', '1.3.0', '2.0.0'];
const comparators = ['','>','>=','<','<=','=','^','~'].flatMap(op => ['*','0','0.0','0.0.0','1','1.2','1.2.3','1.x','1.2.x','1.2.3-alpha','1.2.3+07'].map(v => op + v));
for (const [name, rs, vs] of [['range', ranges, versions], ['comparator', comparators, comparatorVersions]]) {
  for (const range of rs) {
    if (semver.validRange(range) !== null) {
      console.log(name, JSON.stringify(range), vs.map(version => semver.satisfies(version, range) ? '1' : '0').join(''));
    }
  }
}
