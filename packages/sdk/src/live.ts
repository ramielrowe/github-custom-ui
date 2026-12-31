import type { QueryClient } from "@tanstack/react-query";
import type { ChangeSignal } from "./api.generated.ts";
import type { ApiClient } from "./client.ts";
import { ApiError, unwrap } from "./errors.ts";
import { affects, refresh } from "./keys.ts";

/** Changes often come together, so this waits for the others. */
const GATHER = 500;
/** The pause for each request that was sent. It keeps a busy repo from using up the person's hourly limit. */
const PAUSE = 3_000;
/** The same for the live data of jobs, which hardly uses that limit. */
const LIVE_PAUSE = 500;
/** How long to wait for the answers. */
const PATIENCE = 30_000;
/** The backend sends something every 15 seconds. After this long without anything, the connection is dead. */
const SILENCE = 45_000;
const LONGEST_RETRY = 30_000;
/** A hidden tab stops after this long. It needs no updates, and browsers allow only a few connections. */
const HIDDEN = 15_000;

const everything: ChangeSignal = { type: "refresh" };

/** How many requests it takes to load this again. Long lists need one for each part. */
function requestsFor(queries: QueryClient, changes: readonly ChangeSignal[]): number {
  const active = queries.getQueryCache().findAll({ predicate: affects(changes), type: "active" });
  const parts = active.map(
    ({ state }) => (state.data as { pages?: unknown[] } | undefined)?.pages?.length ?? 1,
  );
  return parts.reduce((sum, each) => sum + each, 0);
}

/** How long GitHub refuses this person's requests, in milliseconds. */
function limitedFor(queries: QueryClient): number {
  const active = queries.getQueryCache().findAll({ predicate: affects([everything]), type: "active" });
  const ends = active.map(
    ({ state: { error } }) => (error instanceof ApiError && error.retryAt?.getTime()) || 0,
  );
  return Math.max(0, ...ends) - Date.now();
}

/** Loads again what the signals are about, but not for each signal on its own. */
function gather(queries: QueryClient, wait: number, pause: number) {
  const waiting = new Map<string, ChangeSignal>();
  let timer: ReturnType<typeof setTimeout> | undefined;
  let stopped = false;

  const schedule = (pause: number) => {
    if (!stopped) timer = setTimeout(load, Math.max(pause, limitedFor(queries)));
  };
  const load = async () => {
    // Someone may have found out about the limit since.
    if (limitedFor(queries) > 0) return schedule(0);
    const changes = [...waiting.values()];
    waiting.clear();
    const requests = requestsFor(queries, changes);
    // Without waiting for slow answers, the next round would cancel them, and nothing would ever arrive.
    const tooLong = new AbortController();
    await Promise.race([refresh(queries, changes), sleep(PATIENCE, tooLong.signal)]);
    tooLong.abort();
    if (!stopped) timer = setTimeout(rest, pause * requests);
  };
  const rest = () => {
    timer = undefined;
    if (waiting.size > 0) schedule(0);
  };

  return {
    add(change: ChangeSignal) {
      waiting.set(JSON.stringify(change), change);
      if (timer === undefined) schedule(wait);
    },
    stop() {
      stopped = true;
      clearTimeout(timer);
    },
  };
}

/** Reads server-sent events until the stream ends. Each has one line of data, or is only a sign of life. */
async function read(
  stream: ReadableStream<Uint8Array>,
  onAlive: () => void,
  onChange: (change: ChangeSignal) => void,
) {
  const reader = stream.getReader();
  const decoder = new TextDecoder();
  let rest = "";
  for (;;) {
    const { done, value } = await reader.read();
    if (done) return;
    onAlive();
    const lines = (rest + decoder.decode(value, { stream: true })).split("\n");
    rest = lines.pop() ?? "";
    for (const line of lines) {
      if (line.startsWith("data:")) onChange(JSON.parse(line.slice("data:".length)) as ChangeSignal);
    }
  }
}

function sleep(milliseconds: number, stopped: AbortSignal): Promise<void> {
  return new Promise((resolve) => {
    const done = () => {
      clearTimeout(timer);
      stopped.removeEventListener("abort", done);
      resolve();
    };
    const timer = setTimeout(done, milliseconds);
    stopped.addEventListener("abort", done);
    if (stopped.aborted) done();
  });
}

interface Options {
  api: ApiClient;
  queries: QueryClient;
  onError: (error: unknown) => void;
}

async function stayConnected({ api, queries, onError }: Options, stopped: AbortSignal) {
  const changes = gather(queries, GATHER, PAUSE);
  // On its own, so that it neither waits for slow lists nor holds them up. The backend already gathers it.
  const liveData = gather(queries, 0, LIVE_PAUSE);
  const onChange = (change: ChangeSignal) => (change.type === "live_data" ? liveData : changes).add(change);
  stopped.addEventListener("abort", () => {
    changes.stop();
    liveData.stop();
  });
  let failures = 0;
  while (!stopped.aborted) {
    const started = Date.now();
    const connection = new AbortController();
    const disconnect = () => connection.abort();
    stopped.addEventListener("abort", disconnect);
    let silence = setTimeout(disconnect, SILENCE);
    const onAlive = () => {
      clearTimeout(silence);
      silence = setTimeout(disconnect, SILENCE);
    };
    try {
      const stream = await unwrap<ReadableStream<Uint8Array> | null | undefined>(
        api.GET("/signals", { parseAs: "stream", signal: connection.signal }),
      );
      // Nobody told us what changed before. Requests that are on their way are new enough.
      if (limitedFor(queries) > 0) changes.add(everything);
      else void queries.invalidateQueries({ predicate: affects([everything]) }, { cancelRefetch: false });
      if (stream) await read(stream, onAlive, onChange);
    } catch (error) {
      if (!stopped.aborted) onError(error);
    } finally {
      clearTimeout(silence);
      disconnect();
      stopped.removeEventListener("abort", disconnect);
    }
    // A connection that soon breaks counts as a failure, because each new one loads everything again.
    if (Date.now() - started > LONGEST_RETRY) failures = 0;
    // At random times, so that not everyone comes back at once after the backend restarts.
    const pause = Math.min(LONGEST_RETRY, 2_000 * 2 ** failures) * (0.5 + Math.random() / 2);
    failures += 1;
    await sleep(pause, stopped);
  }
}

/** Keeps the data on the page up to date until the returned function is called. */
export function followChanges(options: Options): () => void {
  let running: AbortController | undefined;
  let hiding: ReturnType<typeof setTimeout> | undefined;
  const stop = () => {
    clearTimeout(hiding);
    running?.abort();
    running = undefined;
  };
  const update = () => {
    clearTimeout(hiding);
    if (document.visibilityState === "hidden") {
      hiding = setTimeout(stop, HIDDEN);
    } else if (!running) {
      running = new AbortController();
      void stayConnected(options, running.signal);
    }
  };
  document.addEventListener("visibilitychange", update);
  update();
  return () => {
    document.removeEventListener("visibilitychange", update);
    stop();
  };
}
