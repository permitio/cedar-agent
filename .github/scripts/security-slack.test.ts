import assert from 'node:assert/strict';
import { test } from 'node:test';
import { preview as main } from '#scripts/security-previews';
import { buildSecurityMessage, SECRET_NAME } from '#scripts/security-slack';
import { posted, recordingIo, RUNNER_ENV, WEBHOOK } from '#scripts/slack-testing';
import { runContext, validatePayload } from '#scripts/slack';

const env = {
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
  DEPENDABOT_OPEN: '3',
  DEPENDABOT_OLDEST_DAYS: '8',
};

async function scheduled(changes: Record<string, string>) {
  const { io, recorded } = recordingIo({ ...env, ...changes });
  assert.equal(await main(io), 0);
  assert.deepEqual(
    recorded.calls.map((call) => call.url),
    [WEBHOOK],
  );
  const [message] = posted(recorded);
  assert.ok(message);
  assert.deepEqual(validatePayload(message), message);
  assert.match(JSON.stringify(message.blocks), /actions\/runs\/42/u);
  return message;
}

test('even an old queue alone stays quiet', async () => {
  const { io, recorded } = recordingIo(env);
  assert.equal(await main(io), 0);
  assert.equal(recorded.calls.length, 0);
});

test('sort advisories worst first and flag an old queue', async () => {
  const message = await scheduled({ REPORT_DIR: 'alert' });
  assert.match(message.text, /Security alert/u);
  const blocks = JSON.stringify(message.blocks);
  assert.match(blocks, /CRITICAL demo-plugin.*LOW demo-library/u);
  assert.match(blocks, /:warning: 3 open. Oldest is 8 days old/u);
});

test('moderate advisories and Gitleaks findings are notices', async () => {
  const message = await scheduled({
    REPORT_DIR: 'notice',
    GITLEAKS_FINDINGS: '2',
    DEPENDABOT_OPEN: '0',
    DEPENDABOT_OLDEST_DAYS: '',
  });
  assert.match(message.text, /Security notice/u);
  const blocks = JSON.stringify(message.blocks);
  assert.match(blocks, /MEDIUM demo-library/u);
  assert.match(blocks, /2 findings to review/u);
  assert.match(blocks, /No open pull requests/u);
  assert.match((await scheduled({ GITLEAKS_FINDINGS: '1' })).text, /Security notice/u);
});

for (const [name, changes, expected] of [
  ['cargo failed', { CARGO_RESULT: 'failure' }, 'Audit failed'],
  ['matrix failed', { IMAGE_RESULT: 'failure' }, 'Image matrix failed'],
  ['audit failed', { AUDIT_RESULT: 'failure' }, 'Audit failed'],
  ['download failed', { AUDIT_DOWNLOAD: 'failure' }, 'Report download failed'],
  ['report missing', { REPORT_DIR: 'absent' }, 'Report missing'],
  ['invalid report', { REPORT_DIR: 'unreadable' }, 'Report unreadable'],
  ['no scan', { GITLEAKS_RESULT: 'skipped' }, 'Scan or upload did not run'],
  ['cancelled', { GITLEAKS_RESULT: 'cancelled' }, 'Scan or upload was cancelled'],
  ['missing output', { GITLEAKS_FINDINGS: '' }, 'Missing result'],
  ['no queue', { DEPENDABOT_OPEN: '' }, 'Queue unavailable'],
  ['no age', { DEPENDABOT_OLDEST_DAYS: '' }, 'Queue unavailable'],
] as const) {
  test(name + ' raises an alert', async () => {
    const message = await scheduled(changes);
    assert.match(message.text, /Security alert/u);
    assert.ok(JSON.stringify(message.blocks).includes(':x: ' + expected));
    assert.doesNotMatch(JSON.stringify(message), /planted/u);
  });
}

test('if nothing ran the alert links to the failed run', async () => {
  const message = await scheduled({
    REPORT_DIR: 'absent',
    AUDIT_RESULT: 'cancelled',
    GITLEAKS_RESULT: 'cancelled',
    GITLEAKS_FINDINGS: '',
  });
  assert.match(message.text, /Scheduled scan failed/u);
  assert.match(JSON.stringify(message.blocks), /produced no scan results/u);
});

test('high advisories are escaped and the message lists at most ten', () => {
  const message = buildSecurityMessage({
    context: runContext(env),
    download: 'success',
    scans: [
      {
        name: 'pnpm audit',
        result: 'success',
        report: {
          state: 'read',
          findings: Array.from({ length: 50 }, () => ({
            name: '<!channel> @here *bold*',
            severity: 'high',
            id: 'GHSA-test',
          })),
        },
      },
    ],
    gitleaks: { result: 'success', findings: 0 },
    dependabot: { open: 1, oldestDays: 7 },
  });
  assert.ok(message);
  assert.deepEqual(validatePayload(message), message);
  assert.match(message.text, /Security alert/u);
  const blocks = JSON.stringify(message.blocks);
  assert.doesNotMatch(blocks, /<!channel>|@here|\*bold\*/u);
  assert.match(blocks, /&lt;!channel&gt;/u);
  assert.match(blocks, /40 more/u);
  assert.match(blocks, /:inbox_tray:/u);
});

test('invalid job inputs fail closed and refused posts fail the step', async () => {
  for (const key of [
    'REPORT_DIR',
    'IMAGE_RESULT',
    'CARGO_RESULT',
    'AUDIT_DOWNLOAD',
    'AUDIT_RESULT',
    'GITLEAKS_RESULT',
  ]) {
    const broken = recordingIo({ ...env, [key]: '' });
    assert.equal(await main(broken.io), 2);
    assert.equal(broken.recorded.calls.length, 0);
  }
  const { io, recorded } = recordingIo({ ...env, GITLEAKS_FINDINGS: '1' }, [
    new Response('invalid_payload', { status: 400 }),
  ]);
  assert.equal(await main(io), 1);
  assert.ok(!recorded.lines.join('').includes(WEBHOOK));
});

for (const [sample, expected] of [
  ['cargo-alert', /Cargo audit advisories.*HIGH demo-crate.*RUSTSEC-0000-0001/u],
  ['image-alert', /Trivy release arm64 advisories.*CRITICAL demo.*CVE-0000-1234/u],
] as const) {
  test(sample + ' raises an alert without echoing tool output', async () => {
    const message = await scheduled({ REPORT_DIR: sample });
    assert.match(message.text, /Security alert/u);
    assert.match(JSON.stringify(message.blocks), expected);
    assert.doesNotMatch(JSON.stringify(message), /planted/u);
  });
}
