import { readFile } from 'node:fs/promises';

const severities = ['critical', 'high', 'moderate', 'low', 'info'];

/** A report or an input that a script cannot use; the message says which. */
export class InputError extends Error {
  override name = 'InputError';
}

function object(value: unknown): Record<string, unknown> {
  if (typeof value !== 'object' || value === null || Array.isArray(value)) {
    throw new InputError('Invalid pnpm audit JSON structure.');
  }
  return value as Record<string, unknown>;
}

function severityOf(value: unknown): string {
  const item = object(value);
  const severity = severities.find((level) => level === item['severity']);
  const name = item['module_name'];
  const id = item['github_advisory_id'] ?? item['id'];
  if (
    !severity ||
    typeof name !== 'string' ||
    !name.trim() ||
    !((typeof id === 'string' && id.trim()) || Number.isSafeInteger(id))
  ) {
    throw new InputError('Incomplete pnpm audit advisory.');
  }
  return severity;
}

/**
 * Count the advisories. Fail closed on registry errors, empty scans and contradictory exit
 * status. The report's own counts can include several vulnerable paths to the same package.
 */
export function countAudit(data: unknown, exitCode: number): number {
  const report = object(data);
  const metadata = object(report['metadata']);
  const total = metadata['totalDependencies'];
  if ('error' in report || typeof total !== 'number' || !Number.isSafeInteger(total) || total < 1) {
    throw new InputError('The pnpm audit report does not confirm a completed scan.');
  }
  const counts = object(metadata['vulnerabilities']);
  const found = Object.values(object(report['advisories'])).map(severityOf);
  for (const level of severities) {
    const count = counts[level];
    const described = found.filter((severity) => severity === level).length;
    if (
      typeof count !== 'number' ||
      !Number.isSafeInteger(count) ||
      count < described ||
      (count > 0 && !described)
    ) {
      throw new InputError('Inconsistent pnpm audit severity counts.');
    }
  }
  if (exitCode !== (found.length ? 1 : 0)) {
    throw new InputError('The pnpm audit exit code disagrees with the report.');
  }
  return found.length;
}

if (import.meta.main) {
  const [, , path, exitCode] = process.argv;
  try {
    if (!path || !exitCode) throw new InputError('Expected pnpm audit report path and exit code.');
    const count = countAudit(JSON.parse(await readFile(path, 'utf8')), Number(exitCode));
    console.log(`pnpm audit completed with ${count} advisories.`);
  } catch (error) {
    console.error(error instanceof InputError ? error.message : 'Cannot read pnpm audit report.');
    process.exitCode = 2;
  }
}
