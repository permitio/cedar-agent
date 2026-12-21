import { readFile } from 'node:fs/promises';
import { InputError } from '#scripts/slack';
import type { Finding } from '#scripts/pnpm-audit';

const severityOrder = ['critical', 'high', 'moderate', 'low', 'unknown'] as const;
export type Advisory = Omit<Finding, 'severity'> & { severity: Finding['severity'] | 'unknown' };

function object(value: unknown): Record<string, unknown> {
  if (!value || typeof value !== 'object' || Array.isArray(value)) {
    throw new InputError('Expected a scanner report object.');
  }
  return value as Record<string, unknown>;
}

function items(value: unknown) {
  if (!Array.isArray(value)) throw new InputError('Incomplete scanner report.');
  return value.map(object);
}

function text(value: unknown) {
  if (typeof value !== 'string' || !value.trim()) throw new InputError('Missing advisory field.');
  return value;
}

function score(value: unknown): Advisory['severity'] {
  if (value === undefined) return 'unknown';
  const n = Number(text(value));
  if (!Number.isFinite(n) || n < 0 || n > 10) throw new InputError('Invalid CVSS score.');
  if (n >= 9) return 'critical';
  if (n >= 7) return 'high';
  if (n >= 4) return 'moderate';
  return n > 0 ? 'low' : 'unknown';
}

function sorted(findings: Advisory[]) {
  const rank = (item: Advisory) => severityOrder.findIndex((level) => level === item.severity);
  return findings.toSorted((a, b) => rank(a) - rank(b));
}

/** Validate the cargo-audit SARIF run and cross-check the tool's exit status. */
export function parseCargo(data: unknown, exitCode?: number): Advisory[] {
  const runs = items(object(data)['runs']);
  const [run] = runs;
  if (!run || runs.length !== 1) throw new InputError('Expected one Cargo audit run.');
  const driver = object(object(run['tool'])['driver']);
  if (driver['name'] !== 'cargo-audit') throw new InputError('Unexpected SARIF driver.');
  const rules = new Map(items(driver['rules']).map((rule) => [text(rule['id']), rule]));
  const results = items(run['results']);
  const findings = results.map((item) => {
    const id = text(item['ruleId']);
    const rule = object(rules.get(id));
    const properties = object(rule['properties']);
    const severity = score(properties['security-severity']);
    const fingerprint = object(item['partialFingerprints'])['cargo-audit/advisory-fingerprint'];
    const [ref, name, version] = text(fingerprint).split(':');
    if (ref !== id || !name || !version || !['error', 'warning'].includes(text(item['level']))) {
      throw new InputError('Inconsistent Cargo advisory.');
    }
    return { id, name, severity };
  });
  if (new Set(findings.map((item) => item.id)).size !== rules.size) {
    throw new InputError('Cargo audit returned rules without corresponding results.');
  }
  const vulnerable = results.some((item) => item['level'] === 'error');
  if (exitCode !== undefined && exitCode !== (vulnerable ? 1 : 0)) {
    throw new InputError('Cargo audit exit code disagrees with the report.');
  }
  return sorted(findings);
}

/** Require an image inventory, including packages, even on a clean scan. */
export function parseImage(data: unknown): Advisory[] {
  const report = object(data);
  if (report['SchemaVersion'] !== 2 || report['ArtifactType'] !== 'container_image') {
    throw new InputError('Expected a Trivy image report.');
  }
  const results = items(report['Results']);
  if (!results.some((result) => items(result['Packages'] ?? []).length > 0)) {
    throw new InputError('Trivy scanned no packages.');
  }
  const findings = results.flatMap((result) =>
    items('Vulnerabilities' in result ? result['Vulnerabilities'] : []).map((item) => {
      const id = text(item['VulnerabilityID']);
      const name = text(item['PkgName']);
      const level = text(item['Severity']).toLowerCase();
      const severity = severityOrder.find(
        (candidate) => candidate === (level === 'medium' ? 'moderate' : level),
      );
      if (!severity) throw new InputError('Invalid Trivy severity.');
      return { id, name, severity };
    }),
  );
  return sorted(findings);
}

if (import.meta.main) {
  const [, , kind, path, exitCode] = process.argv;
  try {
    if (!path || !['image', 'cargo'].includes(kind ?? '') || (kind === 'cargo' && !exitCode)) {
      throw new InputError('Expected scanner kind, path and (for cargo) exit code.');
    }
    const report: unknown = JSON.parse(await readFile(path, 'utf8'));
    const results = kind === 'cargo' ? parseCargo(report, Number(exitCode)) : parseImage(report);
    console.log(`Scan completed with ${results.length} findings.`);
  } catch (error) {
    console.error(error instanceof InputError ? error.message : 'Cannot read scanner report.');
    process.exitCode = 2;
  }
}
