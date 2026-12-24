import { readFile } from 'node:fs/promises';
import { InputError } from '#scripts/pnpm-audit';

const imageSeverities = ['critical', 'high', 'medium', 'low', 'unknown'];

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

function requireCrate(entry: Record<string, unknown>) {
  const crate = object(entry['package']);
  text(crate['name']);
  text(crate['version']);
}

/** Count what `cargo audit --json` found and cross-check the tool's exit status. */
export function countCargo(data: unknown, exitCode: number): number {
  const report = object(data);
  const crates = object(report['lockfile'])['dependency-count'];
  if (typeof crates !== 'number' || !Number.isSafeInteger(crates) || crates < 1) {
    throw new InputError('Cargo audit scanned no crates.');
  }
  const { found, count, list } = object(report['vulnerabilities']);
  const vulnerable = items(list);
  if (count !== vulnerable.length || found !== vulnerable.length > 0) {
    throw new InputError('Inconsistent Cargo audit counts.');
  }
  for (const entry of vulnerable) {
    requireCrate(entry);
    text(object(entry['advisory'])['id']);
  }
  const warnings = Object.entries(object(report['warnings'])).flatMap(([kind, entries]) =>
    items(entries).map((entry) => ({ kind, entry })),
  );
  for (const { kind, entry } of warnings) {
    requireCrate(entry);
    // Only a yanked version has no advisory.
    if (kind !== 'yanked') text(object(entry['advisory'])['id']);
  }
  if (exitCode !== (vulnerable.length ? 1 : 0)) {
    throw new InputError('Cargo audit exit code disagrees with the report.');
  }
  return vulnerable.length + warnings.length;
}

/** Count an image's vulnerabilities. Require its package inventory even on a clean scan. */
export function countImage(data: unknown): number {
  const report = object(data);
  if (report['SchemaVersion'] !== 2 || report['ArtifactType'] !== 'container_image') {
    throw new InputError('Expected a Trivy image report.');
  }
  const results = items(report['Results']);
  if (!results.some((result) => items(result['Packages'] ?? []).length > 0)) {
    throw new InputError('Trivy scanned no packages.');
  }
  const found = results.flatMap((result) =>
    items('Vulnerabilities' in result ? result['Vulnerabilities'] : []),
  );
  for (const item of found) {
    text(item['VulnerabilityID']);
    text(item['PkgName']);
    if (!imageSeverities.includes(text(item['Severity']).toLowerCase())) {
      throw new InputError('Invalid Trivy severity.');
    }
  }
  return found.length;
}

if (import.meta.main) {
  const [, , kind, path, exitCode] = process.argv;
  try {
    if (!path || !['image', 'cargo'].includes(kind ?? '') || (kind === 'cargo' && !exitCode)) {
      throw new InputError('Expected scanner kind, path and (for cargo) exit code.');
    }
    const report: unknown = JSON.parse(await readFile(path, 'utf8'));
    const count = kind === 'cargo' ? countCargo(report, Number(exitCode)) : countImage(report);
    console.log(`Scan completed with ${count} findings.`);
  } catch (error) {
    console.error(error instanceof InputError ? error.message : 'Cannot read scanner report.');
    process.exitCode = 2;
  }
}
