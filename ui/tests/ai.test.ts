import { beforeEach, describe, expect, it } from 'vitest';
import { aiMessage, aiReview, cancelAi } from '../src/lib/repo/extras.ts';
import { repo } from '../src/lib/repo/store.svelte.ts';
import { client } from './support/client.ts';

const stopped = { status: 409, body: { error: 'Cancelled.', cancelled: true } };

describe('a step the agent takes', () => {
  beforeEach(() => client.show());

  it('is stopped by its own ID, whatever else runs', async () => {
    let over = (): void => {};
    client.on('ai/review', () => new Promise((r) => (over = () => r(stopped))));
    const review = aiReview('claude', 'feat/x');
    // A push started since is the newest thing running.
    void repo.write('Push', 'push', { remote: 'origin' });
    const [asked, push] = client.activities;
    const shown = repo.panel?.kind === 'review' ? repo.panel.activity : null;
    expect(shown).toBe(asked);
    expect(push).not.toBe(asked);
    await cancelAi(shown ?? '');
    expect(client.sent.at(-1)?.path).toBe(`/v1/activity/${asked}/cancel`);
    over();
    await review;
    await repo.idle();
    expect(repo.panel).toMatchObject({ kind: 'review', text: null });
    expect(repo.problem).toBeNull();
  });

  it('leaves the message alone when it was stopped, and that is no failure', async () => {
    client.on('ai/message', stopped);
    expect(await aiMessage('claude', false, 'the-id')).toBeNull();
    expect(client.activities).toEqual(['the-id']);
    expect(repo.problem).toBeNull();
    expect(repo.notice).toBe('Stopped Claude Code. Your message is as it was.');
    client.on('ai/message', { status: 502, body: { error: 'The agent stopped with an error: no credit' } });
    expect(await aiMessage('claude', false, 'the-id')).toBeNull();
    expect(repo.problem).toMatchObject({ message: 'The agent stopped with an error: no credit' });
  });
});
