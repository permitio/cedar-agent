import { main, SECRET_NAME } from '#scripts/release-slack';
import { runFailedStep } from '#scripts/run-failed-step';
import type { MessagePreview } from '#scripts/slack-previews';
import { RUNNER_ENV, WEBHOOK } from '#scripts/slack-testing';

const workflow = 'build_release.yml';
const job = 'notify';
const release = {
  ...RUNNER_ENV,
  [SECRET_NAME]: WEBHOOK,
  GITHUB_EVENT_NAME: 'release',
  GITHUB_REF_NAME: '1.2.3',
  CANDIDATE_RESULT: 'success',
  PUBLISH_RESULT: 'success',
  VERIFY_RESULT: 'success',
  RELEASE_TAG: '1.2.3',
  RELEASE_NAME: 'Example release',
  RELEASE_URL: `https://github.com/${RUNNER_ENV.GITHUB_REPOSITORY}/releases/tag/1.2.3`,
  RELEASE_PRERELEASE: 'false',
};
const planted = '<!channel> @here <https://evil.invalid|ping> *bold*';

export const RELEASE_PREVIEWS: MessagePreview[] = [
  {
    name: 'release',
    workflow,
    job,
    cases: [
      {
        name: 'stable',
        when: 'The package is available on crates.io and Docker Hub.',
        env: release,
        run: main,
      },
      {
        name: 'pre-release',
        when: 'The release candidate is on crates.io with an rc tag.',
        env: {
          ...release,
          RELEASE_TAG: '1.2.3-rc.1',
          GITHUB_REF_NAME: '1.2.3-rc.1',
          RELEASE_PRERELEASE: 'true',
          RELEASE_URL: release.RELEASE_URL + '-rc.1',
        },
        run: main,
      },
      {
        name: 'verify-failed',
        when: 'The release was published but verification failed.',
        env: { ...release, VERIFY_RESULT: 'failure' },
        run: main,
      },
      {
        name: 'candidate-failed',
        when: 'The candidate failed its checks.',
        env: {
          ...release,
          CANDIDATE_RESULT: 'failure',
          PUBLISH_RESULT: 'skipped',
          VERIFY_RESULT: 'skipped',
        },
        run: main,
      },
      {
        name: 'publish-failed',
        when: 'Publishing failed.',
        env: { ...release, PUBLISH_RESULT: 'failure', VERIFY_RESULT: 'skipped' },
        run: main,
      },
      {
        name: 'cancelled',
        when: 'GitHub cancelled the release.',
        env: {
          ...release,
          CANDIDATE_RESULT: 'cancelled',
          PUBLISH_RESULT: 'skipped',
          VERIFY_RESULT: 'skipped',
        },
        run: main,
      },
      {
        name: 'worst-case',
        when: 'The release name is long and contains Slack markup.',
        env: { ...release, RELEASE_NAME: planted + '&'.repeat(4000) },
        run: main,
      },
      {
        name: 'fallback',
        when: 'The notification script did not run.',
        env: { ...release, PUBLISH_RESULT: 'failure', VERIFY_RESULT: 'skipped' },
        run: runFailedStep(workflow, job),
      },
    ],
  },
];
