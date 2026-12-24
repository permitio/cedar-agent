import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, delimiter, join } from 'node:path';
import { test, type TestContext } from 'node:test';
import { parse } from 'yaml';

interface Step {
  id?: string;
  name?: string;
  if?: string;
  uses?: string;
  run?: string;
  env?: Record<string, string>;
  with?: Record<string, unknown>;
  'continue-on-error'?: boolean;
}

interface Job {
  name?: string;
  needs?: string | string[];
  if?: string;
  permissions?: Record<string, string>;
  outputs?: Record<string, string>;
  steps?: Step[];
  strategy?: { matrix: Record<string, string[]> };
  'continue-on-error'?: boolean;
}

interface Part {
  type: string;
  title: string;
  job?: string;
  step?: string;
  file?: string;
}

interface Config {
  title?: string;
  'tag-pattern'?: string;
  'publish-job'?: string;
  jobs?: { job: string; title: string }[];
  parts?: Part[];
}

const directory = join(import.meta.dirname, '..', 'workflows');
const files = readdirSync(directory).filter((path) => /\.ya?ml$/u.test(path));
const expression = (code: string) => '${{ ' + code + ' }}';

function jobs(file: string): Record<string, Job> {
  return (parse(readFileSync(join(directory, file), 'utf8')) as { jobs: Record<string, Job> }).jobs;
}

const team = 'PERMITIO_RND_SLACK_WEBHOOK_URL';
const posts = [
  { file: 'ci.yml', id: 'alert', message: 'checks', webhook: team, permissions: {} },
  { file: 'build_release.yml', id: 'notify', message: 'release', webhook: team, permissions: {} },
  {
    file: 'security.yml',
    id: 'notify',
    message: 'security-scan',
    webhook: 'PERMITIO_SECURITY_ALERTS_SLACK_WEBHOOK_URL',
    permissions: { contents: 'read', 'pull-requests': 'read' },
  },
];
type Post = (typeof posts)[number];

function jobOf({ file, id }: Post): Job {
  const job = jobs(file)[id];
  assert.ok(job, `${file} has no job ${id}`);
  return job;
}

/** The step that posts, and the last step, which posts when that one did not start. */
function stepsOf(post: Post): { action: Step; fallback: Step } {
  const [action, fallback] = jobOf(post).steps?.slice(-2) ?? [];
  assert.ok(action && fallback, post.file);
  return { action, fallback };
}

function configOf(file: string): Config {
  const post = posts.find((candidate) => candidate.file === file);
  assert.ok(post);
  return JSON.parse(String(stepsOf(post).action.with?.['config'])) as Config;
}

test('only the posts and their fallbacks read a Slack webhook', () => {
  for (const file of files) {
    const post = posts.find((candidate) => candidate.file === file);
    const reads = JSON.stringify(jobs(file)).match(/\w*SLACK_WEBHOOK_URL/gu) ?? [];
    assert.deepEqual(reads, post ? [post.webhook, post.webhook] : [], file);
  }
});

test('every message goes through the pinned Slack action', () => {
  const users = files.flatMap((file) =>
    Object.entries(jobs(file)).flatMap(([id, job]) =>
      (job.steps ?? [])
        .filter((step) => /slack/iu.test(step.uses ?? ''))
        .map((step) => ({ job: `${file} ${id}`, uses: step.uses ?? '' })),
    ),
  );
  assert.deepEqual(
    users.map(({ job }) => job).toSorted(),
    posts.map(({ file, id }) => `${file} ${id}`).toSorted(),
  );
  assert.equal(new Set(users.map(({ uses }) => uses)).size, 1);
  assert.match(users[0]?.uses ?? '', /^permitio\/actions\/slack-notify@[\da-f]{40}$/u);
});

for (const post of posts) {
  const { file } = post;

  test(`the Slack message of ${file} goes to its channel whatever came before`, () => {
    const job = jobOf(post);
    const { action } = stepsOf(post);
    assert.equal(action.id, 'post');
    assert.equal(action.if, expression('always()'));
    assert.match(job.if ?? '', /^\$\{\{ always\(\)/u);
    assert.equal(action.with?.['webhook-url'], expression(`secrets.${post.webhook}`));
    assert.equal(action.with['message'], post.message);
    assert.equal(action.with['needs'], expression('toJSON(needs)'));
    assert.equal(action.with['if-no-webhook'], undefined);
    assert.equal(action.with['dry-run'], undefined);
    assert.equal(action['continue-on-error'], undefined);
    assert.equal(job['continue-on-error'], undefined);
    assert.deepEqual(job.permissions, post.permissions);
    if (file !== 'ci.yml') {
      const others = Object.keys(jobs(file)).filter((id) => id !== post.id);
      assert.deepEqual([job.needs].flat(), others);
    }
  });

  // The action refuses a job, a step or a placeholder that is not there only when it runs.
  test(`the Slack message of ${file} names only what its job has`, () => {
    const job = jobOf(post);
    const needs = [job.needs].flat().filter((id) => id !== undefined);
    const steps = (job.steps ?? []).flatMap(({ id }) => id ?? []);
    const config = configOf(file);
    for (const part of [...(config.jobs ?? []), ...(config.parts ?? [])] as Partial<Part>[]) {
      if (part.job) assert.ok(needs.includes(part.job), part.job);
      if (part.step) assert.ok(steps.includes(part.step), part.step);
    }
    const sources = new Set([
      'env.RUNNER_TEMP',
      'release.version',
      'run.repository-url',
      'steps.queue.outputs.open',
      'steps.queue.outputs.oldest_days',
      ...needs.flatMap((id) =>
        Object.keys(jobs(file)[id]?.outputs ?? {}).map((name) => `needs.${id}.outputs.${name}`),
      ),
    ]);
    const placeholders = JSON.stringify(config).matchAll(/\{(?<name>[a-z]+(?:\.[\w-]+)+)\}/gu);
    for (const { groups } of placeholders) {
      assert.ok(sources.has(groups?.['name'] ?? ''), groups?.['name']);
    }
  });

  test(`the Slack message of ${file} is replaced by a text when the action did not start`, () => {
    const { fallback } = stepsOf(post);
    assert.equal(fallback.name, 'Post that the message was not posted');
    assert.equal(fallback.if, expression("always() && steps.post.outputs.outcome == ''"));
    assert.equal(fallback['continue-on-error'], undefined);
    assert.equal(fallback.env?.['WEBHOOK'], expression(`secrets.${post.webhook}`));
    assert.equal(fallback.run, stepsOf(posts[0] as Post).fallback.run);
    assert.doesNotMatch(fallback.run ?? '', /\$\{\{/u);
  });
}

// Records the arguments, the file that --config names and the payload instead of posting.
const fakeCurl = `#!${process.execPath}
const { readFileSync, writeFileSync } = require('node:fs');
const args = process.argv.slice(2);
const config = readFileSync(args[args.indexOf('--config') + 1], 'utf8');
const payload = JSON.parse(readFileSync(0, 'utf8'));
writeFileSync(process.env.CURL_LOG, JSON.stringify({ args, config, payload }));
process.exitCode = Number(process.env.CURL_EXIT);
`;
const webhook = 'https://hooks.slack.com/services/T000/B000/planted';

// Nothing escapes the text, so these are all the values that it can hold.
const values: Record<string, string> = {
  'github.repository': 'permitio/cedar-agent',
  'github.run_id': '42',
  'github.server_url': 'https://github.com',
  'needs.ci.result': 'cancelled',
  'needs.publish.result': 'failure',
};

function resolve(text = ''): string {
  return text.replaceAll(/\$\{\{ (?<code>.+?) \}\}/gu, (_, name: string) => {
    const value = values[name];
    assert.ok(value, `${name} is not a value for this text`);
    return value;
  });
}

function runFallback(context: TestContext, post: Post, exit: number) {
  const bin = mkdtempSync(join(tmpdir(), 'cedar-agent-slack-'));
  context.after(() => rmSync(bin, { recursive: true, force: true }));
  writeFileSync(join(bin, 'curl'), fakeCurl, { mode: 0o755 });
  const log = join(bin, 'curl.json');
  const { env, run = '' } = stepsOf(post).fallback;
  const { status, stdout, stderr } = spawnSync('bash', ['-euo', 'pipefail', '-c', run], {
    encoding: 'utf8',
    env: {
      PATH: bin + delimiter + process.env['PATH'],
      CURL_LOG: log,
      CURL_EXIT: String(exit),
      WEBHOOK: webhook,
      TEXT: resolve(env?.['TEXT']),
      RUN: resolve(env?.['RUN']),
    },
  });
  const call = JSON.parse(readFileSync(log, 'utf8')) as {
    args: string[];
    config: string;
    payload: unknown;
  };
  return { status, output: stdout + stderr, ...call };
}

test('the fallback posts its text and keeps the webhook out of the arguments', (context) => {
  const texts: Record<string, string> = {
    'ci.yml':
      ':rotating_light: CI of permitio/cedar-agent did not pass on main. The CI job ended with ' +
      'cancelled.',
    'build_release.yml':
      ':x: Release alert: the release workflow of permitio/cedar-agent could not post its result. ' +
      'The Publish crate, image and assets job ended with failure.',
    'security.yml':
      ':rotating_light: Security alert: the scheduled security scan of permitio/cedar-agent could ' +
      'not post its results, so nothing is known about this scan.',
  };
  const link = '<https://github.com/permitio/cedar-agent/actions/runs/42|View the run>';
  for (const post of posts) {
    const call = runFallback(context, post, 0);
    assert.equal(call.status, 0, call.output);
    assert.deepEqual(call.payload, { text: `${texts[post.file]} ${link}` });
    assert.equal(call.config, `url = "${webhook}"\n`);
    assert.doesNotMatch(call.args.join(' ') + call.output, /hooks\.slack\.com/u);
  }
});

test('the fallback fails when Slack refuses it, without printing the webhook', (context) => {
  const { status, output } = runFallback(context, posts[0] as Post, 22);
  assert.equal(status, 22);
  assert.doesNotMatch(output, /hooks\.slack\.com/u);
});

test('a CI run that did not pass alerts only for a push to this repository', () => {
  const [alert] = posts;
  assert.ok(alert);
  assert.equal(jobOf(alert).needs, 'ci');
  assert.equal(
    jobOf(alert).if?.replaceAll(/\s+/gu, ' '),
    "${{ always() && github.event_name == 'push' && github.repository == 'permitio/cedar-agent' " +
      "&& needs.ci.result != 'success' }}",
  );
});

test('the release message names every job as the workflow does, and the supported tags', () => {
  const config = configOf('build_release.yml');
  assert.equal(config['publish-job'], 'publish');
  assert.deepEqual(
    config.jobs?.map(({ job }) => job),
    ['candidate', 'publish', 'verify'],
  );
  for (const { job, title } of config.jobs ?? []) {
    // The candidate job calls a reusable workflow, and has no name of its own.
    assert.equal(title, jobs('build_release.yml')[job]?.name ?? 'Release candidate', job);
  }
  const tag = new RegExp(`^(?:${config['tag-pattern']})$`, 'u');
  for (const name of ['1.2.3', 'v1.2.3', '1.2.3-alpha.0', '1.2.3-beta.2', '1.2.3-rc.10']) {
    assert.match(name, tag);
  }
  for (const name of ['1.2', '01.2.3', '1.2.3-rc', '1.2.3-preview.1', '1.2.3-rc.01', 'nightly']) {
    assert.doesNotMatch(name, tag);
  }
});

test('the security message reads every report that the scans save', () => {
  const workflow = jobs('security.yml');
  const saved = Object.entries(workflow).flatMap(([id, job]) => {
    const { image = [''], arch = [''] } = job.strategy?.matrix ?? {};
    return (job.steps ?? [])
      .filter((step) => step.uses?.startsWith('actions/upload-artifact@'))
      .flatMap((step) =>
        image.flatMap((name) =>
          arch.map((platform) => {
            const path = String(step.with?.['path'])
              .replace(expression('matrix.image'), name)
              .replace(expression('matrix.arch'), platform);
            return { job: id, file: basename(path), artifact: String(step.with?.['name']) };
          }),
        ),
      );
  });
  const { parts = [] } = configOf('security.yml');
  const reports = parts.filter(({ type }) => type === 'report');
  assert.deepEqual(
    reports.map(({ job, step, file }) => ({ job, step, file })),
    saved.map(({ job, file }) => ({
      job,
      step: 'download',
      file: `{env.RUNNER_TEMP}/audit/${file}`,
    })),
  );
  assert.ok(saved.every(({ artifact }) => artifact.startsWith('dependency-')));
  const download = workflow['notify']?.steps?.find(({ id }) => id === 'download');
  assert.equal(download?.if, expression('always()'));
  assert.equal(download['continue-on-error'], true);
  assert.deepEqual(download.with, {
    pattern: 'dependency-*',
    'merge-multiple': true,
    path: `${expression('runner.temp')}/audit`,
  });
  assert.deepEqual(
    parts.filter(({ type }) => type !== 'report').map(({ type, job, step }) => [type, job ?? step]),
    [
      ['gitleaks', 'gitleaks'],
      ['dependabot-queue', 'queue'],
    ],
  );
  const queue = workflow['notify']?.steps?.find(({ id }) => id === 'queue');
  assert.equal(queue?.if, expression('always()'));
});
