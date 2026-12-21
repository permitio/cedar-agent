// Only counts, package names and advisory identifiers leave the scheduled scan.
import { join } from 'node:path';
import { type Advisory, parseCargo, parseImage } from '#scripts/scan-report';
import { readFile } from 'node:fs/promises';
import { parseAudit } from '#scripts/pnpm-audit';
import {
  type Block,
  codeSpan,
  contextBlock,
  ended,
  type Env,
  escapeMrkdwn,
  fitLines,
  header,
  type Io,
  type JobResult,
  jobResult,
  optionalCount,
  plural,
  processIo,
  required,
  runContext,
  runStep,
  section,
  type SlackPayload,
  type RunContext,
} from '#scripts/slack';

export const SECRET_NAME = 'PERMITIO_SECURITY_ALERTS_SLACK_WEBHOOK_URL';
const levels = {
  critical: 'CRITICAL',
  high: 'HIGH',
  moderate: 'MEDIUM',
  low: 'LOW',
  info: 'LOW',
  unknown: 'UNKNOWN',
} as const;

type AuditReport =
  | { state: 'read'; findings: Advisory[] }
  | { state: 'missing' }
  | { state: 'unreadable' };

interface Scan {
  name: string;
  result: JobResult;
  report: AuditReport;
}

interface ScheduledRun {
  context: RunContext;
  scans: Scan[];
  download: JobResult;
  gitleaks: { result: JobResult; findings: number | null };
  dependabot: { open: number | null; oldestDays: number | null };
}

async function readReport(
  path: string,
  parse: (report: unknown) => Advisory[],
): Promise<AuditReport> {
  try {
    const report = JSON.parse(await readFile(path, 'utf8'));
    return { state: 'read', findings: parse(report) };
  } catch (error) {
    const missing = error instanceof Error && 'code' in error && error.code === 'ENOENT';
    return { state: missing ? 'missing' : 'unreadable' };
  }
}

async function scheduledRun(env: Env): Promise<ScheduledRun> {
  const directory = required(env, 'REPORT_DIR');
  const image = jobResult(env, 'IMAGE_RESULT');
  const scans: Scan[] = [
    {
      name: 'pnpm audit',
      result: jobResult(env, 'AUDIT_RESULT'),
      report: await readReport(join(directory, 'audit.json'), parseAudit),
    },
    {
      name: 'Cargo audit',
      result: jobResult(env, 'CARGO_RESULT'),
      report: await readReport(join(directory, 'cargo.json'), parseCargo),
    },
  ];
  for (const tag of ['latest', 'release']) {
    for (const arch of ['amd64', 'arm64']) {
      const report = await readReport(join(directory, tag + '-' + arch + '.json'), parseImage);
      scans.push({ name: 'Trivy ' + tag + ' ' + arch, result: image, report });
    }
  }
  return {
    context: runContext(env),
    download: jobResult(env, 'AUDIT_DOWNLOAD'),
    scans,
    gitleaks: {
      result: jobResult(env, 'GITLEAKS_RESULT'),
      findings: optionalCount(env, 'GITLEAKS_FINDINGS'),
    },
    dependabot: {
      open: optionalCount(env, 'DEPENDABOT_OPEN'),
      oldestDays: optionalCount(env, 'DEPENDABOT_OLDEST_DAYS'),
    },
  };
}

function auditField({ result, report, name }: Scan, download: JobResult): string {
  const kind = name.startsWith('Trivy') ? 'Image matrix' : 'Audit';
  if (result !== 'success') return `:x: ${kind} ${ended(result)}.`;
  if (download !== 'success') return `:x: Report download ${ended(download)}.`;
  if (report.state !== 'read') return `:x: Report ${report.state}.`;
  if (!report.findings.length) return ':white_check_mark: No advisories.';
  return `:warning: ${plural(report.findings.length, 'advisory', 'advisories')}.`;
}

function gitleaksField({ result, findings }: ScheduledRun['gitleaks']): string {
  if (result !== 'success') return `:x: Scan or upload ${ended(result)}.`;
  if (findings === null) return ':x: Missing result.';
  if (!findings) return ':white_check_mark: No findings.';
  return `:warning: ${plural(findings, 'finding', 'findings')} to review in code scanning.`;
}

function dependabotField({ open, oldestDays }: ScheduledRun['dependabot']): string {
  if (open === null || (open > 0 && oldestDays === null)) return ':x: Queue unavailable.';
  if (!open) return ':white_check_mark: No open pull requests.';
  const age = oldestDays ?? 0;
  const icon = age > 7 ? ':warning:' : ':inbox_tray:';
  return `${icon} ${open} open. Oldest is ${plural(age, 'day', 'days')} old.`;
}

/** A quiet run requires results from every scanner, including a successful queue lookup. */
export function buildSecurityMessage(run: ScheduledRun): SlackPayload | null {
  const { scans, download, gitleaks, dependabot, context } = run;
  const findings = scans.flatMap(({ report }) => (report.state === 'read' ? report.findings : []));
  const incomplete =
    download !== 'success' ||
    scans.some((scan) => scan.result !== 'success' || scan.report.state !== 'read') ||
    gitleaks.result !== 'success' ||
    gitleaks.findings === null ||
    dependabot.open === null ||
    (dependabot.open > 0 && dependabot.oldestDays === null);
  if (!incomplete && !findings.length && !gitleaks.findings) return null;
  const failed = scans.every((scan) => scan.report.state !== 'read') && gitleaks.findings === null;
  const severe = findings.some(({ severity }) => severity === 'critical' || severity === 'high');
  const alert = incomplete || severe;
  const title = alert ? ':rotating_light: Security alert' : ':information_source: Security notice';
  const summary = failed ? 'Scheduled scan failed for' : 'Scheduled security scan of';
  const target = `${escapeMrkdwn(context.repo)} (${escapeMrkdwn(context.branch)})`;
  const text = `${title} · ${summary} ${target}`;
  const fields = [
    ...scans.map((scan) => `*${scan.name}*\n${auditField(scan, download)}`),
    `*Gitleaks (full history)*\n${gitleaksField(gitleaks)}`,
    `*Dependabot queue*\n${dependabotField(dependabot)}`,
  ];
  const blocks: Block[] = [
    alert ? header(`${title} · ${summary} ${context.repo}`) : section(text),
    { type: 'section', fields: fields.map((field) => ({ type: 'mrkdwn', text: field })) },
  ];
  if (failed) blocks.push(section(`<${context.runUrl}|The run> produced no scan results.`));
  for (const { name, report } of scans) {
    if (report.state !== 'read' || !report.findings.length) continue;
    const lines = report.findings.map(
      (item) => `• ${levels[item.severity]} ${escapeMrkdwn(item.name)} · ${codeSpan(item.id)}`,
    );
    blocks.push(section(`*${name} advisories*\n${fitLines(lines, 10)}`));
  }
  blocks.push(contextBlock(context));
  return { text, blocks, unfurl_links: false, unfurl_media: false };
}

/** Publish the scheduled summary. Slack errors and invalid inputs fail the workflow step. */
export async function main(io: Io): Promise<number> {
  return runStep(io, async () => {
    const payload = buildSecurityMessage(await scheduledRun(io.env));
    if (!payload) return { nothing: 'Scheduled scans passed with no findings.' };
    return {
      payload,
      what: 'the scheduled security report',
      secretName: SECRET_NAME,
      notConfigured: `Set ${SECRET_NAME} to receive scheduled security reports.`,
    };
  });
}

if (import.meta.main) process.exitCode = await main(processIo());
