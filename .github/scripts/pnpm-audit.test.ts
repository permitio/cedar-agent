import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { spawnSync } from 'node:child_process';
import { test } from 'node:test';
import { countAudit } from '#scripts/pnpm-audit';

function report(name: string) {
  return join(import.meta.dirname, 'testdata', 'reports', name + '.json');
}

const clean = JSON.parse(readFileSync(report('clean'), 'utf8'));
const alert = JSON.parse(readFileSync(report('alert'), 'utf8'));

test('the scheduled scan accepts completed scans with or without advisories', () => {
  assert.equal(countAudit(clean, 0), 0);
  assert.equal(countAudit(alert, 1), 2);
});

test('reject missing, invalid or inconsistent counts and unexpected command results', () => {
  const metadata = clean.metadata;
  for (const [data, reason] of [
    [null, /structure/u],
    [{}, /structure/u],
    [[], /structure/u],
    [{ ...clean, error: { message: 'offline' } }, /completed scan/u],
    [{ ...clean, metadata: { ...metadata, totalDependencies: 0 } }, /completed scan/u],
    [{ ...clean, metadata: { ...metadata, vulnerabilities: { high: -1 } } }, /counts/u],
    [{ ...alert, metadata: clean.metadata }, /counts/u],
    [{ ...alert, advisories: { '123': {} } }, /Incomplete/u],
    [{ ...clean, metadata: alert.metadata }, /counts/u],
  ] as const) {
    assert.throws(() => countAudit(data, 0), reason);
  }
  assert.throws(() => countAudit(clean, 1), /exit/u);
  assert.throws(() => countAudit(alert, 0), /exit/u);
  assert.throws(() => countAudit(alert, 2), /exit/u);
});

test('a broken audit fails the scan job without echoing its output', () => {
  const command = join(import.meta.dirname, 'pnpm-audit.ts');
  for (const [file, code, expected] of [
    ['alert', '1', 0],
    ['clean', '0', 0],
    ['clean', '1', 2],
    ['missing', '1', 2],
    ['unreadable', '1', 2],
  ] as const) {
    const result = spawnSync(process.execPath, [command, report(file), code], { encoding: 'utf8' });
    assert.equal(result.status, expected, result.stderr);
    assert.doesNotMatch(result.stdout + result.stderr, /planted/u);
  }
});
