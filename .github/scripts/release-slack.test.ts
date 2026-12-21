import assert from 'node:assert/strict';
import { describe, it } from 'node:test';
import { buildReleasePayload, main, RELEASE_JOBS, SECRET_NAME } from '#scripts/release-slack';
import { ended, validatePayload } from '#scripts/slack';
import { posted, recordingIo, RUNNER_ENV, WEBHOOK } from '#scripts/slack-testing';

const ENV = {
  ...RUNNER_ENV,
  GITHUB_EVENT_NAME: 'release',
  GITHUB_REF_NAME: '1.2.3',
  [SECRET_NAME]: WEBHOOK,
  CANDIDATE_RESULT: 'success',
  PUBLISH_RESULT: 'success',
  VERIFY_RESULT: 'success',
  RELEASE_TAG: '1.2.3',
  RELEASE_NAME: 'Test release',
  RELEASE_URL: `https://github.com/${RUNNER_ENV.GITHUB_REPOSITORY}/releases/tag/1.2.3`,
  RELEASE_PRERELEASE: 'false',
};

describe('release notifications', () => {
  for (const tag of ['1.2.3', 'v1.2.3']) {
    it(`links crates.io, Docker Hub and GitHub for ${tag}`, async () => {
      const { io, recorded } = recordingIo({ ...ENV, RELEASE_TAG: tag });
      assert.equal(await main(io), 0);
      assert.deepEqual(
        recorded.calls.map((call) => call.url),
        [WEBHOOK],
      );
      const [message] = posted(recorded);
      assert.ok(message);
      assert.match(
        message.text,
        /cedar-agent 1\.2\.3 is available on crates\.io, Docker Hub and GitHub/,
      );
      const blocks = JSON.stringify(message.blocks);
      assert.ok(blocks.includes('https://crates.io/crates/cedar-agent/1.2.3'));
      assert.ok(blocks.includes('https://hub.docker.com/r/permitio/cedar-agent/tags'));
      assert.ok(blocks.includes(`<${ENV.RELEASE_URL}|Test release>`));
      assert.ok(blocks.includes('/actions/runs/42'));
    });
  }

  for (const channel of ['alpha', 'beta', 'rc']) {
    it(`announces a ${channel} prerelease after verification`, () => {
      const version = '1.2.3-' + channel + '.1';
      const message = buildReleasePayload({
        ...ENV,
        RELEASE_TAG: 'v' + version,
        RELEASE_URL: ENV.RELEASE_URL + '-' + channel + '.1',
        RELEASE_PRERELEASE: 'true',
      });
      assert.deepEqual(validatePayload(message), message);
      assert.ok(JSON.stringify(message).includes('Pre-release (' + channel + ')'));
      assert.ok(
        JSON.stringify(message).includes('https://crates.io/crates/cedar-agent/' + version),
      );
    });
  }

  for (const { name, variable } of RELEASE_JOBS) {
    for (const result of ['failure', 'cancelled', 'skipped'] as const) {
      it(`reports when ${name} ${ended(result)}`, () => {
        const message = buildReleasePayload({ ...ENV, [variable]: result });
        assert.deepEqual(validatePayload(message), message);
        assert.match(message.text, /Release failed/);
        assert.ok(JSON.stringify(message.blocks).includes(`:x: ${name} ${ended(result)}`));
        assert.equal(
          JSON.stringify(message.blocks).includes('Upload may have finished'),
          variable !== 'CANDIDATE_RESULT' && result !== 'skipped',
        );
      });
    }
  }

  it('handles untrusted names and a rejected tag without pinging the channel', () => {
    const message = buildReleasePayload({
      ...ENV,
      CANDIDATE_RESULT: 'failure',
      PUBLISH_RESULT: 'skipped',
      VERIFY_RESULT: 'skipped',
      RELEASE_TAG: '<!channel>',
      RELEASE_NAME: '@here',
    });
    assert.deepEqual(validatePayload(message), message);
    assert.ok(message.text.includes('&lt;!channel&gt;'));
    assert.ok(!JSON.stringify(message.blocks).includes('@here'));
  });

  for (const [key, value] of [
    ['RELEASE_TAG', '1.01.2'],
    ['RELEASE_TAG', '1.2.3-rc.01'],
    ['RELEASE_TAG', '1.2.3|foo>'],
    ['VERIFY_RESULT', ''],
    ['RELEASE_TAG', '1.2.3-rc.1'],
    ['RELEASE_URL', 'https://github.com/other/project/releases/tag/v1'],
    ['RELEASE_URL', `${ENV.RELEASE_URL}|foo>`],
    ['RELEASE_PRERELEASE', 'true'],
    ['RELEASE_PRERELEASE', ''],
    ['CANDIDATE_RESULT', ''],
    ['PUBLISH_RESULT', 'unknown'],
  ] as const) {
    it(`rejects invalid ${key}=${value}`, async () => {
      const { io, recorded } = recordingIo({ ...ENV, [key]: value });
      assert.equal(await main(io), 2);
      assert.equal(recorded.calls.length, 0);
    });
  }

  it('fails the notify step when Slack refuses the message', async () => {
    const { io, recorded } = recordingIo(ENV, [new Response('invalid_payload', { status: 400 })]);
    assert.equal(await main(io), 1);
    assert.ok(!recorded.lines.join('').includes(WEBHOOK));
  });
});
