import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test, type TestContext } from 'node:test';

const hash = (input: string) => createHash('sha256').update(input).digest('hex');

function fixture(context: TestContext, version = '1.2.3', arches = ['amd64', 'arm64']) {
  const cwd = mkdtempSync(join(tmpdir(), 'cedar-check-'));
  context.after(() => rmSync(cwd, { recursive: true, force: true }));
  const candidate = join(cwd, 'candidate');
  const output = join(cwd, 'output');
  const index = JSON.stringify({
    manifests: arches.map((architecture) => ({
      platform: { os: 'linux', architecture },
      digest: `sha256:${hash(architecture)}`,
    })),
  });
  const crate = `target/package/cedar-agent-${version}.crate`;
  const arm = 'cedar-agent-aarch64-unknown-linux-gnu.tar.gz';
  const intel = 'cedar-agent-x86_64-unknown-linux-gnu.tar.gz';
  const files: Record<string, string> = {
    [arm]: 'arm',
    [intel]: 'x86',
    [crate]: 'source',
    'image.tar': 'image',
    'index.json': index,
    'amd64.cdx.json': 'amd64',
    'arm64.cdx.json': 'arm64',
  };
  mkdirSync(join(candidate, 'target/package'), { recursive: true });
  mkdirSync(join(cwd, 'target/package'), { recursive: true });
  writeFileSync(join(cwd, crate), 'source');
  let sums = '';
  for (const [file, body] of Object.entries(files)) {
    writeFileSync(join(candidate, file), body);
    sums += `${hash(body)}  ${file}\n`;
  }
  writeFileSync(join(candidate, 'SHA256SUMS'), sums);
  writeFileSync(output, '');
  const commands = {
    cargo: 'if [[ $1 == metadata ]]; then echo "$META"; else echo "$1"; fi',
    gh: 'if [[ $1 == api ]]; then echo "$RESPONSE"; else echo "$*"; fi',
    curl: 'echo "$RESPONSE"',
    skopeo: 'if [[ $1 == inspect ]]; then printf %s "$INDEX"; else echo "$*"; fi',
    git: 'echo 123456',
    docker: 'test -x target/amd64/release/cedar-agent && test -x target/arm64/release/cedar-agent',
    trivy: `
      while [[ $1 != --output ]]; do shift; done
      if [[ $2 == *.cdx.json ]]; then
        echo '{"bomFormat":"CycloneDX","components":[{}]}' > "$2"
      else
        echo "$REPORT" > "$2"
      fi`,
  };
  for (const [name, script] of Object.entries(commands)) {
    writeFileSync(join(cwd, name), `#!/usr/bin/env bash\nset -euo pipefail\n${script}\n`, {
      mode: 0o755,
    });
  }
  function run(script: string, env: Record<string, string> = {}) {
    return spawnSync('bash', [join(import.meta.dirname, `${script}.sh`)], {
      cwd,
      encoding: 'utf8',
      env: {
        PATH: `${cwd}:${process.env['PATH']}`,
        RUNNER_TEMP: cwd,
        GITHUB_OUTPUT: output,
        GITHUB_REPOSITORY: 'fixture/agent',
        META: JSON.stringify({ packages: [{ name: 'cedar-agent', version }] }),
        RELEASE_TAG: version,
        RELEASE_PRERELEASE: 'false',
        EXPECTED_SHA256: hash(sums),
        VERSION: version,
        INDEX: index,
        ...env,
      },
    });
  }
  return { run, output, candidate, arm, intel, index, cwd };
}

test('the checked archives, crate, index and both platforms produce exact signing inputs', (t) => {
  const { run, output, index } = fixture(t);
  const result = run('check-release', { RELEASE_TAG: 'v1.2.3' });
  assert.equal(result.status, 0, result.stderr);
  assert.equal(
    readFileSync(output, 'utf8'),
    `amd64=sha256:${hash('amd64')}\narm64=sha256:${hash('arm64')}\n` +
      `index=sha256:${hash(index)}\nversion=1.2.3\n`,
  );
});

test('release tag, version and prerelease flag must agree', (t) => {
  const { run } = fixture(t, '1.2.3-rc.1');
  assert.equal(run('check-release', { RELEASE_PRERELEASE: 'true' }).status, 0);
  assert.notEqual(run('check-release').status, 0);
  assert.notEqual(run('check-release', { RELEASE_TAG: '1.2.3' }).status, 0);
  assert.notEqual(fixture(t, '01.2.3').run('check-release').status, 0);
});

test('reject corrupt files, missing platforms and incorrect candidate digests', (t) => {
  const { run, arm, candidate } = fixture(t);
  assert.notEqual(run('check-release', { EXPECTED_SHA256: hash('bad') }).status, 0);
  writeFileSync(join(candidate, arm), 'modified');
  assert.notEqual(run('check-release').status, 0);
  const missing = fixture(t, '1.2.3', ['amd64']);
  assert.notEqual(missing.run('check-release').status, 0);
});

test('crate retries compare the published checksum before skipping a duplicate upload', (t) => {
  const { run } = fixture(t);
  function publish(vers: string, body: string) {
    return run('publish-crate', {
      RESPONSE: JSON.stringify({ name: 'cedar-agent', vers, cksum: hash(body) }),
    });
  }
  const existing = publish('1.2.3', 'source');
  assert.equal(existing.status, 0, existing.stderr);
  assert.doesNotMatch(existing.stdout, /publish/u);
  assert.notEqual(publish('1.2.3', 'other').status, 0);
  assert.match(publish('1.2.2', 'other').stdout, /publish/u);
  assert.notEqual(run('publish-crate', { RESPONSE: '{}' }).status, 0);
});

test('binary retries only upload missing assets and fail for digest conflicts', (t) => {
  const { run, arm, intel } = fixture(t);
  function publish(body: string) {
    return run('publish-binaries', {
      RESPONSE: JSON.stringify([{ name: arm, digest: `sha256:${hash(body)}` }]),
    });
  }
  const uploaded = publish('arm');
  assert.equal(uploaded.status, 0, uploaded.stderr);
  assert.ok(uploaded.stdout.includes(`release upload 1.2.3 ${intel}`));
  assert.ok(!uploaded.stdout.includes(`release upload 1.2.3 ${arm}`));
  assert.notEqual(publish('different').status, 0);
});

test('only a current stable release moves the Docker latest tag', (t) => {
  const { run } = fixture(t);
  const current = run('publish-image', { RESPONSE: '1.2.3' });
  assert.equal(current.status, 0, current.stderr);
  assert.match(current.stdout, /:latest/u);
  assert.doesNotMatch(run('publish-image', { RESPONSE: '1.2.4' }).stdout, /:latest/u);
  const preview = run('publish-image', { RELEASE_PRERELEASE: 'true' });
  assert.equal(preview.status, 0, preview.stderr);
  assert.doesNotMatch(preview.stdout, /:latest/u);
});

test('both static binaries enter the image while the downloadable archives stay intact', (t) => {
  const { run, candidate, output, cwd, arm, intel } = fixture(t);
  writeFileSync(join(candidate, 'container-x86_64'), 'static-x86');
  writeFileSync(join(candidate, 'container-aarch64'), 'static-arm');
  const built = run('build-image', { REPORT: '{"Results":[{"Packages":[{}]}]}' });
  assert.equal(built.status, 0, built.stderr);
  assert.equal(readFileSync(join(cwd, 'target/arm64/release/cedar-agent'), 'utf8'), 'static-arm');
  assert.equal(readFileSync(join(cwd, 'target/amd64/release/cedar-agent'), 'utf8'), 'static-x86');
  assert.equal(readFileSync(join(candidate, arm), 'utf8'), 'arm');
  assert.equal(readFileSync(join(candidate, intel), 'utf8'), 'x86');
  const digest = readFileSync(output, 'utf8')
    .trim()
    .replace(/^sha256=/u, '');
  const checked = run('check-release', { EXPECTED_SHA256: digest });
  assert.equal(checked.status, 0, checked.stderr);
});

test('reject images without an inventory and those with fixable severe vulnerabilities', (t) => {
  for (const report of [
    '{"Results":[]}',
    '{"Results":[{"Packages":[{}],"Vulnerabilities":[{"PkgName":"fixture"}]}]}',
  ]) {
    const { run, candidate } = fixture(t);
    writeFileSync(join(candidate, 'container-x86_64'), 'static-x86');
    writeFileSync(join(candidate, 'container-aarch64'), 'static-arm');
    assert.notEqual(run('build-image', { REPORT: report }).status, 0);
  }
});
