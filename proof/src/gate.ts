import { randomBytes } from "node:crypto";
import { mkdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { GitHub, type Fetch } from "./github.ts";
import { Proof, type Config, type User } from "./proof.ts";
import { setUpRepo, type Step, type Target } from "./setup.ts";

type AppCredentials = Pick<Config, "appId" | "clientId" | "clientSecret" | "privateKey"> & { slug: string };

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
  #fetch: Fetch;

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

  /** Continues with an app that was registered before a restart. */
  async resume(): Promise<void> {
    const saved = this.#read<AppCredentials>("app.json");
    if (saved) await this.#useApp(saved);
  }

  async #useApp({ slug, ...credentials }: AppCredentials): Promise<void> {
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
    if (this.setupSteps.every((step) => step.ok)) this.#write("setup.json", { publicUrl: this.options.publicUrl });
  }

  /** The repo holds the tunnel address, so a new address means setting it up again. */
  isSetUp(): boolean {
    return this.#read<{ publicUrl: string }>("setup.json")?.publicUrl === this.options.publicUrl;
  }
}
