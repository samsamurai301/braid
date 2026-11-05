// The live stream (ADR-007): one WebSocket, MessagePack frames from the
// daemon, JSON frames to it. Reconnects with backoff and resumes from the
// last version it saw.

import { decode } from '@msgpack/msgpack';
import type { ClientMsg, ServerMsg } from './types.ts';

export type StreamStatus = 'connecting' | 'open' | 'closed';

export interface StreamHooks {
  message(msg: ServerMsg): void;
  status(s: StreamStatus): void;
  /** What to send on (re)connect. */
  subscription(): { open: string[]; since: number | null };
}

const MAX_BACKOFF = 8000;

export class Stream {
  private socket: WebSocket | null = null;
  private backoff = 500;
  private timer: ReturnType<typeof setTimeout> | null = null;
  private stopped = false;

  constructor(
    private readonly token: string,
    private readonly ws: string,
    private readonly hooks: StreamHooks,
  ) {}

  start(): void {
    this.stopped = false;
    this.connect();
  }

  stop(): void {
    this.stopped = true;
    if (this.timer) clearTimeout(this.timer);
    this.socket?.close();
    this.socket = null;
  }

  send(msg: ClientMsg): void {
    if (this.socket?.readyState === WebSocket.OPEN) this.socket.send(JSON.stringify(msg));
  }

  /** Resubscribes, e.g. after a version gap. */
  resync(): void {
    const { open, since } = this.hooks.subscription();
    this.send({ t: 'subscribe', ws: this.ws, open, since });
  }

  private connect(): void {
    this.hooks.status('connecting');
    const scheme = location.protocol === 'https:' ? 'wss' : 'ws';
    const socket = new WebSocket(`${scheme}://${location.host}/v1/stream`, [
      'braid.v1',
      `braid.token.${this.token}`,
    ]);
    socket.binaryType = 'arraybuffer';
    this.socket = socket;
    socket.onopen = () => {
      this.backoff = 500;
      this.hooks.status('open');
      this.resync();
    };
    socket.onmessage = (ev: MessageEvent<ArrayBuffer | string>) => {
      if (typeof ev.data === 'string') return;
      try {
        this.hooks.message(decode(new Uint8Array(ev.data)) as ServerMsg);
      } catch (e) {
        console.warn('braid: unreadable stream frame', e);
      }
    };
    socket.onclose = () => {
      if (this.socket !== socket) return;
      this.socket = null;
      this.hooks.status('closed');
      if (this.stopped) return;
      this.timer = setTimeout(() => this.connect(), this.backoff);
      this.backoff = Math.min(this.backoff * 2, MAX_BACKOFF);
    };
  }
}
