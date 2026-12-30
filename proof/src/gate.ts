import { randomBytes } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { GitHub, type Fetch } from "./github.ts";
import { Proof, type Config, type User } from "./proof.ts";
import { setUpRepo, type Step, type Target } from "./setup.ts";

type AppCredentials = Pick<Config, "appId" | "clientId" | "clientSecret" | "privateKey"> & { slug: string; org: string };

export interface Options extends Target {
  /** Holds the app's credentials. In the stack this is a Docker volume. */
  dataDir: string;
  timing?: Config["timing"];
}

/** Takes the test from nothing to ready: register the app, install it, then set up the repo. */
export class Gate {
  readonly options: Options;
  readonly github: GitHub;
  proof: Proof | undefined;
  slug: string | undefined;
  setupSteps: Step[] = [];
  readonly #fetch: Fetch;
  #connecting: Promise<void> | undefined;

  constructor(options: Options, fetchImpl: Fetch = fetch) {
    this.options = options;
    this.#fetch = fetchImpl;
    this.github = new GitHub(fetchImpl);
    mkdirSync(options.dataDir, { recursive: true });
  }

  #read<T>(name: string): T | undefined {
    try {
      return JSON.parse(readFileSync(join(this.options.dataDir, name), "utf8")) as T;
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === "ENOENT") return undefined;
      throw error;
    }
  }

  #write(name: string, value: unknown): void {
    // Rename, so a crash cannot leave half a file.
    const path = join(this.options.dataDir, name);
    writeFileSync(`${path}.new`, JSON.stringify(value), { mode: 0o600 });
    renameSync(`${path}.new`, path);
  }

  hasApp(): boolean {
    return existsSync(join(this.options.dataDir, "app.json"));
  }

  /** Continues with the saved app, after a restart or a failed first try. */
  async resume(): Promise<void> {
    const saved = this.#read<AppCredentials>("app.json");
    if (saved) await this.#useApp(saved);
  }

  /** Two connections at once could leave GitHub with a different webhook secret than ours. */
  async #useApp(saved: AppCredentials): Promise<void> {
    this.#connecting ??= this.#connect(saved).finally(() => (this.#connecting = undefined));
    await this.#connecting;
  }

  async #connect({ slug, org: appOrg, ...credentials }: AppCredentials): Promise<void> {
    if (appOrg !== this.options.org) throw new Error(`The saved app belongs to ${appOrg}, not ${this.options.org}`);
    const { org, repo, publicUrl, timing } = this.options;
    const webhookSecret = randomBytes(32).toString("hex");
    const proof = new Proof({ org, repo, publicUrl, webhookSecret, timing, ...credentials }, this.#fetch);
    await proof.connectWebhook();
    this.proof = proof;
    this.slug = slug;
  }

  /** Finishes registering the app. GitHub gives its credentials once, in exchange for this code. */
  async createApp(code: string): Promise<void> {
    const app = await this.github.json<{
      id: number;
      slug: string;
      client_id: string;
      client_secret: string;
      pem: string;
    }>(undefined, "POST", `/app-manifests/${encodeURIComponent(code)}/conversions`);
    const saved: AppCredentials = {
      slug: app.slug,
      org: this.options.org,
      appId: String(app.id),
      clientId: app.client_id,
      clientSecret: app.client_secret,
      privateKey: app.pem,
    };
    this.#write("app.json", saved);
    await this.#useApp(saved);
  }

  /** The token is used here and then forgotten. It is never saved. */
  async setUp(user: User, token: string): Promise<void> {
    this.setupSteps = await setUpRepo(this.github, token, user.login, this.options);
    if (this.setupSteps.every((step) => step.ok)) this.#write("setup.json", this.#target());
  }

  #target(): Target {
    const { org, repo, publicUrl } = this.options;
    return { org, repo, publicUrl };
  }

  /** The repo holds the tunnel address, so a new address means setting it up again. */
  isSetUp(): boolean {
    return JSON.stringify(this.#read<Target>("setup.json")) === JSON.stringify(this.#target());
  }
}
