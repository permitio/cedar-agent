// The notify job of build_release.yml runs this after every release attempt.
import {
  contextBlock,
  ended,
  type Env,
  escapeMrkdwn,
  header,
  InputError,
  type Io,
  jobResult,
  matching,
  type Message,
  processIo,
  required,
  runContext,
  runStep,
  section,
  type SlackPayload,
} from '#scripts/slack';

export const SECRET_NAME = 'PERMITIO_RND_SLACK_WEBHOOK_URL';
const PACKAGE = 'cedar-agent';
const REGISTRY_URL = `https://crates.io/crates/${PACKAGE}`;
const IMAGE_URL = `https://hub.docker.com/r/permitio/${PACKAGE}/tags`;
const number = '(?:0|[1-9][0-9]*)';
const tagPattern = new RegExp(
  `^v?(${number}[.]${number}[.]${number}(?:-(alpha|beta|rc)[.]${number})?)$`,
  'u',
);

export const RELEASE_JOBS = [
  { name: 'Release candidate', variable: 'CANDIDATE_RESULT' },
  { name: 'Publish crate, image and assets', variable: 'PUBLISH_RESULT' },
  { name: 'Verify published artifacts', variable: 'VERIFY_RESULT' },
] as const;

/** Build the release announcement or list the gates that prevented completion. */
export function buildReleasePayload(env: Env): SlackPayload {
  const context = runContext(env);
  const tag = required(env, 'RELEASE_TAG');
  const url = required(env, 'RELEASE_URL');
  const releaseUrl = new URL(`${context.repoUrl}/releases/tag/`);
  if (!url.startsWith(releaseUrl.href) || /[\s<>|&]/.test(url)) {
    throw new InputError('RELEASE_URL must link to a release in this repository.');
  }
  const title = escapeMrkdwn(env['RELEASE_NAME'] || tag, 150) || 'View release';
  const link = `<${url}|${title}>`;
  const jobs = RELEASE_JOBS.map(({ name, variable }) => ({
    name,
    result: jobResult(env, variable),
  }));
  const failed = jobs.filter(({ result }) => result !== 'success');
  if (failed.length > 0) {
    const reason = failed.map(({ name, result }) => `${name} ${ended(result)}`).join('. ');
    const lines = jobs.map(
      ({ name, result }) =>
        `${result === 'success' ? ':white_check_mark:' : ':x:'} ${name} ${ended(result)}`,
    );
    const publishStopped = failed.some(
      ({ name, result }) =>
        (name === 'Publish crate, image and assets' && result !== 'skipped') ||
        (name === 'Verify published artifacts' && result !== 'skipped'),
    );
    const destinations = `<${REGISTRY_URL}|crates.io>, <${IMAGE_URL}|Docker Hub> and GitHub`;
    const advice = publishStopped ? `\nCheck ${destinations} first. Upload may have finished.` : '';
    return {
      text: `:x: Release failed for ${PACKAGE} ${escapeMrkdwn(tag)}. ${reason}.`,
      blocks: [
        header(`:x: Release failed for ${PACKAGE} ${tag}`),
        section(`${link}\n${lines.join('\n')}${advice}`),
        contextBlock(context),
      ],
      unfurl_links: false,
      unfurl_media: false,
    };
  }

  const [, version, channel] = tagPattern.exec(tag) ?? [];
  const prerelease = matching(env, 'RELEASE_PRERELEASE', /^(?:true|false)$/u) === 'true';
  if (!version || Boolean(channel) !== prerelease) {
    throw new InputError('The release tag must agree with the prerelease flag.');
  }
  const kind = channel ? 'Pre-release (' + channel + ')' : 'Stable release';
  const crate = `<${REGISTRY_URL}/${version}|${PACKAGE} ${version}>`;
  const image = `<${IMAGE_URL}|Docker Hub>`;
  return {
    text: `:rocket: ${PACKAGE} ${version} is available on crates.io, Docker Hub and GitHub.`,
    blocks: [section(`:rocket: *${kind}*\n${crate} · ${image} · ${link}`), contextBlock(context)],
    unfurl_links: false,
    unfurl_media: false,
  };
}

/** Post only via the configured release webhook. See runStep for exit codes. */
export async function main(io: Io): Promise<number> {
  return runStep(io, async (): Promise<Message> => ({
    payload: buildReleasePayload(io.env),
    secretName: SECRET_NAME,
    what: 'the release outcome',
    notConfigured: `Set ${SECRET_NAME} to post release outcomes.`,
  }));
}

if (import.meta.main) {
  process.exitCode = await main(processIo());
}
