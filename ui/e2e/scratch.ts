// A workspace of its own for the specs that write: real git repos in a
// temporary folder, added to the running daemon and forgotten afterwards,
// so nothing here touches the workspace the other specs share.
import { execFileSync } from 'node:child_process';
import { appendFileSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { expect, type APIRequestContext, type Page } from '@playwright/test';

export const token = process.env.BRAID_TOKEN ?? '';
export const auth = { Authorization: `Bearer ${token}` };

export class Scratch {
  readonly root = realpathSync(mkdtempSync(join(tmpdir(), 'braid-scratch-')));
  /** Beside the workspace, not in it: files the agents would keep elsewhere. */
  readonly beside = realpathSync(mkdtempSync(join(tmpdir(), 'braid-beside-')));
  ws = '';

  git(dir: string, ...args: string[]): string {
    return execFileSync('git', ['-C', join(this.root, dir), ...args], {
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'pipe'],
      env: { ...process.env, GIT_CONFIG_GLOBAL: '/dev/null', GIT_CONFIG_NOSYSTEM: '1' },
    }).trimEnd();
  }

  repo(name: string, files: Record<string, string>, message = 'Start'): void {
    mkdirSync(join(this.root, name), { recursive: true });
    this.git(name, 'init', '-q', '-b', 'main');
    for (const [k, v] of [['user.name', 'Robin Example'], ['user.email', 'robin@example.com'], ['commit.gpgsign', 'false']] as const) {
      this.git(name, 'config', k, v);
    }
    this.commit(name, message, files);
  }

  commit(dir: string, message: string, files: Record<string, string>): string {
    for (const [path, text] of Object.entries(files)) this.write(`${dir}/${path}`, text);
    this.git(dir, 'add', '-A');
    this.git(dir, 'commit', '-qm', message);
    return this.git(dir, 'rev-parse', 'HEAD');
  }

  write(path: string, text: string): void {
    mkdirSync(dirname(join(this.root, path)), { recursive: true });
    writeFileSync(join(this.root, path), text);
  }

  read(path: string): string {
    return readFileSync(join(this.root, path), 'utf8');
  }

  async add(request: APIRequestContext): Promise<void> {
    const res = await request.post('/v1/workspaces', { headers: auth, data: { path: this.root } });
    const body = (await res.json()) as { id?: string; error?: string };
    expect(body.error).toBeUndefined();
    this.ws = body.id ?? '';
    expect(this.ws).not.toBe('');
  }

  async forget(request: APIRequestContext): Promise<void> {
    if (this.ws) await request.post('/v1/workspaces/forget', { headers: auth, data: { ws: this.ws } });
  }

  /** Braid, showing this workspace. Returns the errors the page logs. */
  async open(page: Page, scheme: 'light' | 'dark' = 'light'): Promise<string[]> {
    const errors: string[] = [];
    page.on('console', (m) => {
      if (m.type() === 'error') errors.push(m.text());
    });
    page.on('pageerror', (e) => errors.push(e.message));
    await page.emulateMedia({ colorScheme: scheme, reducedMotion: 'reduce' });
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.addInitScript((t) => sessionStorage.setItem('braid.token', t), token);
    await page.goto(`/app/#ws=${this.ws}`);
    await expect(page.locator('.totals')).toContainText('changed in 24 h', { timeout: 15_000 });
    return errors;
  }
}

/** A Claude Code session, as its hooks and its own session file show it. */
export class Agent {
  private readonly file: string;
  private calls = 0;

  constructor(
    private readonly lab: Scratch,
    private readonly request: APIRequestContext,
    readonly id: string,
    readonly dir: string,
    readonly model = 'claude-opus-5-6',
  ) {
    this.file = join(lab.beside, `${id}.jsonl`);
  }

  async hook(name: string, more: object = {}): Promise<void> {
    const res = await this.request.post('/hooks/claude-code', {
      headers: auth,
      data: { hook_event_name: name, session_id: this.id, cwd: join(this.lab.root, this.dir), transcript_path: this.file, ...more },
    });
    expect(res.status()).toBe(200);
    // Braid never answers for the person: no decision, ever.
    expect(await res.text()).toBe('{}');
  }

  /** Starts, and is given something to do. */
  async start(): Promise<void> {
    await this.hook('SessionStart', { source: 'startup', model: this.model });
    await this.hook('UserPromptSubmit', { prompt: 'Not kept by Braid' });
  }

  /** Writes a file the way the Write tool does. */
  async write(path: string, text: string): Promise<void> {
    const full = join(this.lab.root, this.dir, path);
    const before = this.lab.read(`${this.dir}/${path}`);
    const call = {
      tool_name: 'Write',
      tool_use_id: `${this.id}-${++this.calls}`,
      tool_input: { file_path: full, content: text },
    };
    await this.hook('PreToolUse', call);
    this.lab.write(`${this.dir}/${path}`, text);
    await this.hook('PostToolUse', { ...call, tool_response: { content: text, originalFile: before } });
  }

  async run(command: string): Promise<void> {
    const call = { tool_name: 'Bash', tool_use_id: `${this.id}-${++this.calls}`, tool_input: { command } };
    await this.hook('PreToolUse', call);
    await this.hook('PostToolUse', { ...call, tool_response: { stdout: '', stderr: '' } });
  }

  /** One response in the session's own file: what usage is counted from. */
  respond(input: number, output: number): void {
    const n = ++this.calls;
    appendFileSync(
      this.file,
      `${JSON.stringify({
        type: 'assistant',
        timestamp: new Date().toISOString(),
        requestId: `req_${this.id}_${n}`,
        message: {
          id: `msg_${this.id}_${n}`, model: this.model, role: 'assistant', content: [],
          usage: { input_tokens: input, output_tokens: output, cache_read_input_tokens: 0, cache_creation_input_tokens: 0 },
        },
      })}\n`,
    );
  }
}
