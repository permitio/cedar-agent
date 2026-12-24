import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { readFileSync, readdirSync } from 'node:fs';
import { join } from 'node:path';
import { test } from 'node:test';
import { parse } from 'yaml';

interface Step {
  uses?: string;
  run?: string;
  with?: Record<string, unknown>;
}

interface Job {
  name?: string;
  needs?: string[];
  if?: string;
  uses?: string;
  'runs-on'?: string;
  'timeout-minutes'?: number;
  environment?: string;
  permissions?: Record<string, string>;
  steps?: Step[];
}

interface Workflow {
  jobs: Record<string, Job>;
  on: Record<string, unknown>;
}

const directory = join(import.meta.dirname, '..', 'workflows');

function read(file: string): Workflow {
  return parse(readFileSync(join(directory, file), 'utf8')) as Workflow;
}

const ci = read('ci.yml');
const release = read('build_release.yml');

const dependabot = parse(readFileSync(join(directory, '..', 'dependabot.yml'), 'utf8')) as {
  updates: {
    'package-ecosystem': string;
    directory: string;
    'versioning-strategy'?: string;
    cooldown: Record<string, number | string[]>;
    'commit-message': { 'prefix-development'?: string };
    ignore?: { 'dependency-name': string; 'update-types': string[] }[];
  }[];
};

test('Cargo uses the default Dependabot versioning strategy', () => {
  const cargo = dependabot.updates.find((entry) => entry['package-ecosystem'] === 'cargo');
  assert.equal(cargo?.directory, '/');
  assert.equal(cargo['versioning-strategy'] ?? 'auto', 'auto');
});

test('Dependabot uses only supported cooldowns for each ecosystem', () => {
  const defaults = { 'default-days': 7 };
  const semver = { ...defaults, 'semver-major-days': 14 };
  const cooldowns = dependabot.updates.map((entry) => [entry['package-ecosystem'], entry.cooldown]);
  assert.deepEqual(Object.fromEntries(cooldowns), {
    cargo: semver,
    'rust-toolchain': defaults,
    docker: defaults,
    npm: semver,
    'github-actions': { ...defaults, exclude: ['permitio/actions*'] },
    'pre-commit': defaults,
  });
});

test('only npm distinguishes development dependencies in commit prefixes', () => {
  for (const entry of dependabot.updates) {
    const ecosystem = entry['package-ecosystem'];
    const prefix = entry['commit-message']['prefix-development'];
    assert.equal(prefix, ecosystem === 'npm' ? 'deps-dev' : undefined, ecosystem);
  }
});

test('Dependabot tracks private workflow tools at the root and keeps Node types aligned', () => {
  const npm = dependabot.updates.find((entry) => entry['package-ecosystem'] === 'npm');
  assert.equal(npm?.directory, '/');
  assert.deepEqual(npm.ignore, [
    { 'dependency-name': '@types/node', 'update-types': ['version-update:semver-major'] },
  ]);
  const manifest = join(import.meta.dirname, '..', '..', 'package.json');
  const pkg = JSON.parse(readFileSync(manifest, 'utf8')) as {
    private: boolean;
    engines: { node: string };
    devDependencies: { '@types/node': string };
  };
  assert.equal(pkg.private, true);
  assert.equal(pkg.devDependencies['@types/node'].split('.')[0], pkg.engines.node.split('.')[0]);
});

test('every PR runs the CI aggregate with all gates and no path filters', () => {
  assert.deepEqual(ci.on, { pull_request: null, push: { branches: ['main'] } });
  const aggregate = ci.jobs['ci'];
  assert.equal(aggregate?.name, 'CI');
  assert.equal(aggregate.if, '${{ always() }}');
  const gates = Object.keys(ci.jobs).filter((job) => job !== 'ci' && job !== 'alert');
  assert.deepEqual(aggregate.needs?.toSorted(), gates.toSorted());
  assert.equal(ci.jobs['candidate']?.uses, './.github/workflows/candidate.yml');
});

function runGate(event: string, changes: Record<string, string> = {}): number | null {
  const results: Record<string, string> = {
    candidate: 'success',
    secrets: 'success',
    review: event === 'push' ? 'skipped' : 'success',
    ...changes,
  };
  const checks = Object.fromEntries(
    Object.entries(results).map(([id, result]) => [id, { result }]),
  );
  const command = ci.jobs['ci']?.steps?.[0]?.run;
  assert.ok(command);
  return spawnSync('bash', ['-euo', 'pipefail', '-c', command], {
    env: { PATH: process.env['PATH'], GITHUB_EVENT_NAME: event, CHECKS: JSON.stringify(checks) },
  }).status;
}

test('aggregate rejects failures, cancellations and every unexpected skip', () => {
  for (const event of ['push', 'pull_request']) {
    assert.equal(runGate(event), 0);
    for (const job of ['candidate', 'secrets', 'review']) {
      for (const result of ['failure', 'cancelled', 'skipped']) {
        if (event === 'push' && job === 'review' && result === 'skipped') continue;
        assert.notEqual(runGate(event, { [job]: result }), 0, `${job} ${result} on ${event}`);
      }
    }
  }
});

test('only a published release can publish artifacts and verification is read-only', () => {
  assert.deepEqual(release.on, { release: { types: ['published'] } });
  assert.equal(release.jobs['candidate']?.uses, ci.jobs['candidate']?.uses);
  assert.deepEqual(release.jobs['publish']?.needs, 'candidate');
  assert.equal(release.jobs['publish']?.environment, 'release');
  assert.equal(release.jobs['publish']?.permissions?.['id-token'], 'write');
  assert.deepEqual(release.jobs['verify']?.needs, ['candidate', 'publish']);
  assert.deepEqual(release.jobs['verify']?.permissions, { contents: 'read', attestations: 'read' });
  assert.equal(release.jobs['verify']?.environment, undefined);
  assert.deepEqual(release.jobs['notify']?.needs, ['candidate', 'publish', 'verify']);
});

for (const file of readdirSync(directory).filter((path) => /\.ya?ml$/u.test(path))) {
  test(`${file} pins actions, jobs, checkouts and the publishing boundary`, () => {
    const workflow = read(file);
    for (const [id, job] of Object.entries(workflow.jobs)) {
      if (file !== 'build_release.yml' || id !== 'publish') {
        assert.equal(job.permissions?.['id-token'], undefined, id);
      }
      if (job.uses) continue;
      assert.equal(job['runs-on'], id === 'binary' ? '${{ matrix.runner }}' : 'ubuntu-24.04', id);
      assert.ok((job['timeout-minutes'] ?? 0) > 0, id);
      for (const step of job.steps ?? []) {
        if (!step.uses) continue;
        assert.match(step.uses, /@[a-f\d]{40}$/u);
        if (step.uses.startsWith('actions/checkout@')) {
          assert.equal(step.with?.['persist-credentials'], false, id);
        }
        if (step.uses.startsWith('actions/setup-node@')) {
          assert.equal(step.with?.['package-manager-cache'], false, id);
          assert.equal(step.with?.['node-version-file'], 'package.json', id);
        }
        if (step.uses.startsWith('pnpm/action-setup@')) {
          assert.equal(step.with?.['package_json_file'] ?? 'package.json', 'package.json', id);
        }
      }
    }
  });
}
