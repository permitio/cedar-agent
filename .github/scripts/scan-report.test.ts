import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { test } from 'node:test';
import { parseCargo, parseImage } from '#scripts/scan-report';

const file = (name: string) =>
  join(import.meta.dirname, 'testdata', 'security-slack', name + '.json');
const sample = (name: string) => JSON.parse(readFileSync(file(name), 'utf8'));

test('Cargo rejects missing and inconsistent reports and validates status', () => {
  assert.deepEqual(parseCargo(sample('cargo'), 0), []);
  const alert = sample('cargo-alert');
  assert.deepEqual(parseCargo(alert, 1), [
    { id: 'RUSTSEC-0000-0001', name: 'demo-crate', severity: 'high' },
  ]);
  for (const report of [null, {}, { runs: [] }, { runs: [{}] }])
    assert.throws(() => parseCargo(report));
  const incomplete = sample('cargo-alert');
  incomplete.runs[0].results = [];
  assert.throws(() => parseCargo(incomplete, 0));
  assert.throws(() => parseCargo(alert, 0));
  assert.throws(() => parseCargo(alert, 2));
  assert.throws(() => parseCargo(sample('cargo'), 1));
  alert.runs[0].results[0].level = 'warning';
  assert.equal(parseCargo(alert, 0).length, 1);
  alert.runs[0].results[0].ruleId = 'missing';
  assert.throws(() => parseCargo(alert, 0));
});

test('Cargo translates scores, including warnings without a CVSS rating', () => {
  const alert = sample('cargo-alert');
  const score = alert.runs[0].tool.driver.rules[0].properties;
  for (const [value, severity] of [
    ['9', 'critical'],
    ['7', 'high'],
    ['4', 'moderate'],
    ['0.1', 'low'],
    [undefined, 'unknown'],
  ] as const) {
    score['security-severity'] = value;
    assert.equal(parseCargo(alert)[0]?.severity, severity);
  }
  for (const value of ['invalid', '11', '-1']) {
    score['security-severity'] = value;
    assert.throws(() => parseCargo(alert));
  }
});

test('image scans require a package inventory and recognized severities', () => {
  const clean = sample('image');
  assert.deepEqual(parseImage(clean), []);
  const incomplete = sample('image');
  incomplete.Results[0].Vulnerabilities = null;
  assert.throws(() => parseImage(incomplete));
  const alert = sample('image-alert');
  const finding = alert.Results[0].Vulnerabilities[0];
  alert.Results[0].Vulnerabilities.unshift({ ...finding, Severity: 'MEDIUM' });
  assert.deepEqual(
    parseImage(alert).map((item) => item.severity),
    ['critical', 'moderate'],
  );
  finding.Severity = 'unsupported';
  for (const data of [
    null,
    alert,
    {},
    { ...clean, Results: [] },
    { ...clean, Results: null },
    { ...clean, Results: [{ Packages: [] }] },
  ]) {
    assert.throws(() => parseImage(data));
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
