import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { test } from 'node:test';
import { countCargo, countImage } from '#scripts/scan-report';

const file = (name: string) => join(import.meta.dirname, 'testdata', 'reports', name + '.json');
const sample = (name: string) => JSON.parse(readFileSync(file(name), 'utf8'));

test('Cargo counts vulnerabilities and warnings, and only vulnerabilities exit with 1', () => {
  const alert = sample('cargo-alert');
  assert.equal(countCargo(sample('cargo'), 0), 0);
  assert.equal(countCargo(alert, 1), 3);
  const warned = { ...alert, vulnerabilities: { found: false, count: 0, list: [] } };
  assert.equal(countCargo(warned, 0), 2);
  for (const [report, code] of [
    [sample('cargo'), 1],
    [warned, 1],
    [alert, 0],
    [alert, 2],
  ]) {
    assert.throws(() => countCargo(report, code), /exit code/u);
  }
});

test('Cargo rejects reports that are missing, empty or in another format', () => {
  const clean = sample('cargo');
  for (const [report, reason] of [
    [null, /report object/u],
    [{}, /report object/u],
    [{ version: '2.1.0', runs: [] }, /report object/u],
    [{ ...clean, lockfile: { 'dependency-count': 0 } }, /no crates/u],
    [{ ...clean, lockfile: {} }, /no crates/u],
    [{ ...clean, vulnerabilities: undefined }, /report object/u],
    [{ ...clean, vulnerabilities: { found: false, count: 0 } }, /Incomplete/u],
    [{ ...clean, vulnerabilities: { found: false, count: 1, list: [] } }, /counts/u],
    [{ ...clean, vulnerabilities: { found: true, count: 0, list: [] } }, /counts/u],
    [{ ...clean, warnings: undefined }, /report object/u],
    [{ ...clean, warnings: { yanked: null } }, /Incomplete/u],
  ] as const) {
    assert.throws(() => countCargo(report, 0), reason);
  }
});

test('Cargo needs the crate of every entry, and the advisory unless it was yanked', () => {
  for (const kind of ['vulnerable', 'unmaintained', 'yanked']) {
    for (const [field, value] of [
      ['package', { name: 'demo-crate' }],
      ['package', { name: ' ', version: '1.2.0' }],
      ['package', null],
      ['advisory', { id: '' }],
      ['advisory', null],
    ] as const) {
      const report = sample('cargo-alert');
      const [entry] = kind === 'vulnerable' ? report.vulnerabilities.list : report.warnings[kind];
      entry[field] = value;
      if (kind === 'yanked' && field === 'advisory') {
        assert.equal(countCargo(report, 1), 3);
      } else {
        assert.throws(() => countCargo(report, 1), /advisory field|report object/u);
      }
    }
  }
});

test('image scans require a package inventory and recognized severities', () => {
  const clean = sample('image');
  assert.equal(countImage(clean), 0);
  const incomplete = sample('image');
  incomplete.Results[0].Vulnerabilities = null;
  assert.throws(() => countImage(incomplete));
  const alert = sample('image-alert');
  const finding = alert.Results[0].Vulnerabilities[0];
  alert.Results[0].Vulnerabilities.unshift({ ...finding, Severity: 'MEDIUM' });
  assert.equal(countImage(alert), 2);
  finding.Severity = 'unsupported';
  for (const data of [
    null,
    alert,
    {},
    { ...clean, Results: [] },
    { ...clean, Results: null },
    { ...clean, Results: [{ Packages: [] }] },
  ]) {
    assert.throws(() => countImage(data));
  }
});

test('only complete reports can reach workflow artifacts', () => {
  const cli = join(import.meta.dirname, 'scan-report.ts');
  for (const [scanner, name, code, expected] of [
    ['cargo', 'cargo-alert', '1', 0],
    ['cargo', 'cargo', '1', 2],
    ['cargo', 'cargo', '', 2],
    ['cargo', 'unreadable', '1', 2],
    ['image', 'missing', '', 2],
    ['image', 'image-alert', '', 0],
    ['other', 'image', '', 2],
  ] as const) {
    const result = spawnSync(process.execPath, [cli, scanner, file(name), code], {
      encoding: 'utf8',
    });
    assert.equal(result.status, expected, result.stderr);
    assert.doesNotMatch(result.stdout + result.stderr, /planted/u);
  }
});
