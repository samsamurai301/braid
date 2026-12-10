// Signing in and calling the daemon's HTTP API.
//
// `braid open` puts a one-time code in the URL fragment. It's traded once
// for the per-install token, which stays in this tab's sessionStorage, so
// the token never appears in a URL, history or a process list.

const TOKEN_KEY = 'braid.token';
let token: string | null = null;

export class ApiError extends Error {
  constructor(
    readonly status: number,
    message: string,
    /** The whole JSON answer, for errors that carry more than words. */
    readonly body: Record<string, unknown> = {},
  ) {
    super(message);
  }
}

function stored(): string | null {
  try {
    return sessionStorage.getItem(TOKEN_KEY);
  } catch {
    return null;
  }
}

function store(t: string): void {
  try {
    sessionStorage.setItem(TOKEN_KEY, t);
  } catch {
    // Private mode: the token lives for this page only.
  }
}

export interface SignIn {
  token: string | null;
  /** Workspace named in the link, if any. */
  ws: string | null;
  error: string | null;
}

export async function signIn(): Promise<SignIn> {
  const params = new URLSearchParams(location.hash.slice(1));
  const code = params.get('code');
  const ws = params.get('ws');
  if (!code) {
    token = stored();
    return { token, ws, error: null };
  }
  // Drop the code from the address bar and history straight away.
  history.replaceState(null, '', location.pathname + location.search + (ws ? `#ws=${ws}` : ''));
  const res = await fetch('/v1/session', {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ code }),
  });
  if (res.ok) {
    const body = (await res.json()) as { token: string };
    token = body.token;
    store(token);
    return { token, ws, error: null };
  }
  token = stored();
  const body = (await res.json().catch(() => ({}))) as { error?: string };
  return {
    token,
    ws,
    error: token ? null : (body.error ?? 'This link has expired. Run `braid open` again.'),
  };
}

export function currentToken(): string | null {
  return token;
}

export async function api<T>(path: string, init: RequestInit = {}): Promise<T> {
  const res = await fetch(path, {
    ...init,
    headers: { ...init.headers, authorization: `Bearer ${token ?? ''}` },
  });
  const body = (await res.json().catch(() => ({}))) as { error?: string };
  if (!res.ok) throw new ApiError(res.status, body.error ?? `Request failed (${res.status}).`, body);
  return body as T;
}
