import { mkdir, writeFile } from 'node:fs/promises';
import { join } from 'node:path';

import { RELEASE_PREVIEWS } from '#scripts/release-previews';
import { SECURITY_PREVIEWS } from '#scripts/security-previews';
import { posted, recordingIo } from '#scripts/slack-testing';
import { type Io, type SlackPayload, validatePayload } from '#scripts/slack';

export interface MessagePreview {
  readonly name: string;
  readonly workflow: string;
  readonly job: string;
  readonly cases: readonly {
    readonly name: string;
    readonly when: string;
    readonly env: Readonly<Record<string, string>>;
    readonly run: (io: Io) => Promise<number>;
    readonly expectCode?: number;
  }[];
}

export const MESSAGES: readonly MessagePreview[] = [...SECURITY_PREVIEWS, ...RELEASE_PREVIEWS];

interface Preview {
  readonly message: string;
  readonly name: string;
  readonly when: string;
  readonly payload: SlackPayload | null;
}

/** Render each notification through its real entry point without contacting Slack. */
export async function buildPreviews(): Promise<Preview[]> {
  const previews: Preview[] = [];
  for (const message of MESSAGES) {
    for (const entry of message.cases) {
      const { io, recorded } = recordingIo(entry.env);
      const code = await entry.run(io);
      const payloads = posted(recorded);
      if (code !== (entry.expectCode ?? 0) || payloads.length > 1) {
        throw new Error(
          `${message.name}--${entry.name}: exit ${code}, ${payloads.length} posts. ` +
            recorded.lines.join(' | '),
        );
      }
      previews.push({
        message: message.name,
        name: entry.name,
        when: entry.when,
        payload: payloads[0] ?? null,
      });
    }
  }
  return previews;
}

if (import.meta.main) {
  const dir = join(import.meta.dirname, 'slack-previews');
  await mkdir(dir, { recursive: true });
  for (const preview of await buildPreviews()) {
    const file = `${preview.message}--${preview.name}.json`;
    const payload = preview.payload;
    let link = 'No post';
    if (payload) {
      const { blocks } = validatePayload(payload);
      link =
        'https://app.slack.com/block-kit-builder#' + encodeURIComponent(JSON.stringify({ blocks }));
    }
    await writeFile(join(dir, file), JSON.stringify(preview, null, 2) + '\n');
    console.log(`${file}: ${link}`);
  }
}
