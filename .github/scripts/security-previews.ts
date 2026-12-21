import { copyFile, mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { Io } from '#scripts/slack';
import { runFailedStep } from '#scripts/run-failed-step';
import { main, SECRET_NAME } from '#scripts/security-slack';
import type { MessagePreview } from '#scripts/slack-previews';
import { RUNNER_ENV, WEBHOOK } from '#scripts/slack-testing';

const workflow = 'security.yml';
const job = 'notify';
const scan = {
  ...RUNNER_ENV,
  [SECRET_NAME]: WEBHOOK,
  GITHUB_EVENT_NAME: 'schedule',
  CARGO_RESULT: 'success',
  IMAGE_RESULT: 'success',
  REPORT_DIR: 'clean',
  AUDIT_RESULT: 'success',
  AUDIT_DOWNLOAD: 'success',
  GITLEAKS_RESULT: 'success',
  GITLEAKS_FINDINGS: '0',
  DEPENDABOT_OPEN: '2',
  DEPENDABOT_OLDEST_DAYS: '8',
};

const fixtures = join(import.meta.dirname, 'testdata', 'security-slack');

/** Create one isolated artifact directory for a preview, then run the actual notifier. */
export async function preview(io: Io): Promise<number> {
  const name = io.env['REPORT_DIR'];
  if (!name) return main(io);
  const directory = await mkdtemp(join(tmpdir(), 'scan-preview-'));
  const materialize = (file: string, sample: string) =>
    copyFile(join(fixtures, sample + '.json'), join(directory, file + '.json'));
  try {
    if (!['missing', 'absent'].includes(name)) {
      await materialize('audit', ['cargo-alert', 'image-alert'].includes(name) ? 'clean' : name);
      await materialize('cargo', name === 'cargo-alert' ? name : 'cargo');
      for (const file of ['latest-amd64', 'latest-arm64', 'release-amd64', 'release-arm64']) {
        const alert = name === 'image-alert' && file === 'release-arm64';
        await materialize(file, alert ? name : 'image');
      }
    }
    return await main({ ...io, env: { ...io.env, REPORT_DIR: directory } });
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
}

const cases = [
  { name: 'clean', when: 'All scans passed with no findings.', env: scan, run: preview },
  ...['notice', 'alert', 'image-alert', 'cargo-alert', 'unreadable', 'missing'].map((name) => ({
    name,
    when: `Dependency report case: ${name}.`,
    env: { ...scan, REPORT_DIR: name },
    run: preview,
  })),
  {
    name: 'image-failed',
    when: 'One or more image scans failed.',
    env: { ...scan, IMAGE_RESULT: 'failure' },
    run: preview,
  },
  {
    name: 'cargo-failed',
    when: 'The Rust dependency scan failed.',
    env: { ...scan, CARGO_RESULT: 'failure' },
    run: preview,
  },
  {
    name: 'download-failed',
    when: 'The audit succeeded but the download failed.',
    env: { ...scan, AUDIT_DOWNLOAD: 'failure' },
    run: preview,
  },
  {
    name: 'history',
    when: 'Review a redacted Gitleaks finding.',
    env: { ...scan, GITLEAKS_FINDINGS: '1' },
    run: preview,
  },
  {
    name: 'queue-failed',
    when: 'GitHub did not return the Dependabot queue.',
    env: { ...scan, DEPENDABOT_OPEN: '' },
    run: preview,
  },
  {
    name: 'cancelled',
    when: 'The scan stopped before the jobs completed.',
    env: {
      ...scan,
      AUDIT_RESULT: 'cancelled',
      IMAGE_RESULT: 'cancelled',
      CARGO_RESULT: 'cancelled',
      AUDIT_DOWNLOAD: 'failure',
      REPORT_DIR: 'missing',
      GITLEAKS_RESULT: 'cancelled',
      GITLEAKS_FINDINGS: '',
    },
    run: preview,
  },
  {
    name: 'worst-case',
    when: 'A long branch name includes Slack markup.',
    env: {
      ...scan,
      GITHUB_REF_NAME: '<!channel> @here <https://evil.invalid|ping> *bold*' + '&'.repeat(4000),
      REPORT_DIR: 'alert',
    },
    run: preview,
  },
  {
    name: 'fallback',
    when: 'The notification script did not run.',
    env: scan,
    run: runFailedStep(workflow, job),
  },
];
export const SECURITY_PREVIEWS: MessagePreview[] = [
  { name: 'security-scheduled', workflow, job, cases },
];
