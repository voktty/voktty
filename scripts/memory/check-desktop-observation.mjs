import assert from "node:assert/strict";
import { execFile, spawn } from "node:child_process";
import { once } from "node:events";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { promisify } from "node:util";
import { build } from "vite";

const root = resolve(import.meta.dirname, "../..");
const desktop = join(root, "src-tauri/target/debug/voktty");
const cli = desktop + "-cli";
const execute = promisify(execFile);
const origin = "http://127.0.0.1:5173";
const sshFixture = process.env.VOKTTY_MEMORY_DESKTOP_SSH === "1";
const bundle = await build({
  configFile: false,
  publicDir: false,
  envFile: false,
  logLevel: "error",
  resolve: { alias: { "@": join(root, "src") } },
  build: {
    write: false,
    target: "es2022",
    rollupOptions: {
      input: join(import.meta.dirname, "desktop-observation.js"),
      output: { entryFileNames: "main.js" },
    },
  },
});
const chunks = new Map(
  bundle.output
    .filter((item) => item.type === "chunk")
    .map((item) => ["/" + item.fileName, item.code]),
);
const home = await mkdtemp(join(tmpdir(), "voktty-observation-"));
const project = join(home, "project");
const state = join(home, "data", "app.voktty.voktty");
const env = {
  PATH: process.env.PATH,
  DISPLAY: process.env.DISPLAY,
  XAUTHORITY: process.env.XAUTHORITY,
  DBUS_SESSION_BUS_ADDRESS: process.env.DBUS_SESSION_BUS_ADDRESS,
  LANG: "C.UTF-8",
  HOME: home,
  XDG_CONFIG_HOME: join(home, "config"),
  XDG_DATA_HOME: join(home, "data"),
  XDG_CACHE_HOME: join(home, "cache"),
  XDG_RUNTIME_DIR: home,
  WEBKIT_DISABLE_DMABUF_RENDERER: "1",
  VOKTTY_REMOTE_HELPER_PATH: process.env.VOKTTY_MEMORY_MUSL === "1"
    ? join(root, "src-tauri/target/x86_64-unknown-linux-musl/release/voktty-remote")
    : desktop + "-remote",
};

let registration;
let expectedId;
let evidence;

async function prepareHandoff() {
  const input = await readFile(join(import.meta.dirname, "blocked-verdict.json"), "utf8");
  const verdict = JSON.parse(input);
  const command = async (data, ...args) => {
    const pending = execute(cli, ["memory", ...args, "--json"], {
      cwd: project, env, timeout: 12000,
    });
    if (data) pending.child.stdin.end(JSON.stringify(data));
    return JSON.parse((await pending).stdout).result;
  };
  const run = (...args) => command(null, ...args);
  const publish = async (data) => {
    const preview = await command(data, "finish", "--preview");
    return command(data, "finish", "--accept-review", preview.review);
  };
  const tied = { ...verdict, task: "T-4", deliveredAt: "2026-01-01-1159" };
  const blocked = await publish(tied);
  const delivered = await publish({
    ...tied, agent: "reviewer", state: "delivered", next: "review results",
  });
  const before = await run("brief", verdict.task);
  const saved = await publish(verdict);
  const { latestHandoff: tie } = await run("brief", tied.task);
  assert.deepEqual(tie, {
    ambiguous: true, candidates: [blocked.path, delivered.path].sort(), omitted: 0,
  });
  const { latestHandoff: latest, digest } = await run("brief", verdict.task);
  const changed = await run("delta", verdict.task, "--since", before.digest);
  assert.equal(changed.changed, true);
  assert.deepEqual(changed.latestHandoff, latest);
  const unchanged = await run("delta", verdict.task, "--since", digest);
  assert.equal(unchanged.changed, false);
  assert.equal(unchanged.latestHandoff, null);
  assert.equal(latest.path, saved.path);
  assert.equal(latest.ambiguous, false);
  assert.equal(latest.reference, ".voktty/PROJECT.md");
  const fields = ["state", "tested", "skipped", "risks", "next", "revision"];
  for (const field of fields) assert.equal(latest[field], verdict[field]);
  assert.equal(latest.integration, "unverified");
  const cutTask = "T-53";
  const cut = await publish({ ...verdict, task: cutTask, deliveredAt: "2026-01-01-1158" });
  const cutPath = join(project, cut.path);
  const original = await readFile(cutPath, "utf8");
  const truncated = original.replace(/- integratedAt: unknown\n$/, "");
  assert.notEqual(truncated, original);
  await writeFile(cutPath, truncated);
  assert.equal((await run("brief", cutTask)).latestHandoff ?? null, null);
  return {
    cut: { task: cutTask, path: cut.path, text: truncated },
    published: await readFile(join(project, latest.path), "utf8"),
    tiedTask: tied.task,
    choices: [
      { path: blocked.path, state: "blocked" },
      { path: delivered.path, state: "delivered" },
    ],
    task: verdict.task,
    milestone: verdict.milestone,
    path: latest.path,
    fields: [...fields, "integration"].map((key) => "- " + key + ": " + latest[key]),
    reference: latest.reference,
    text: await readFile(join(project, latest.reference), "utf8"),
  };
}

const server = createServer((req, res) => {
  res.setHeader("Cache-Control", "no-store");
  if (req.headers.host !== "127.0.0.1:5173") return res.writeHead(403).end();
  if (req.method === "GET") {
    if (req.url === "/") {
      res.setHeader("Content-Type", "text/html");
      return res.end(
        '<div id="root"></div><script type="module" src="/main.js"></script>',
      );
    }
    if (req.url === "/project") return res.end(project);
    if (req.url === "/evidence") return res.end(JSON.stringify(evidence));
    if (req.url === "/ssh")
      return res.end(sshFixture ? "yes" : "");
    if (req.url === "/prior") return res.end(expectedId ?? "");
    if (chunks.has(req.url)) {
      res.setHeader("Content-Type", "text/javascript");
      return res.end(chunks.get(req.url));
    }
  }
  if (req.method === "POST" && req.headers.origin === origin && registration) {
    const current = registration;
    if (req.url === "/partial" || req.url === "/restore") {
      const path = join(project, ".voktty/plans/oversized-fixture.md");
      const change = req.url === "/partial"
        ? writeFile(path, "x".repeat(262145), { flag: "wx" })
        : rm(path);
      void change.then(() => res.end(), (error) => {
        current.reject(error);
        res.writeHead(500).end();
      });
      return;
    }
    if (sshFixture && /^\/elapsed\/\d{1,6}$/.test(req.url)) {
      console.log(expectedId ? "Document timeout" : "Channel loss", req.url.slice(9), "ms");
      return res.end();
    }
    if (sshFixture && req.url === "/fault") {
      const mode = expectedId ? "delay" : "drop";
      void writeFile("/tmp/fixture/response-fault", mode, { flag: "wx" }).then(
        () => res.end(mode),
        (error) => {
          current.reject(error);
          res.writeHead(500).end();
        },
      );
      return;
    }
    if (/^\/failed\/[a-z]+$/.test(req.url)) {
      current.reject(new Error("Desktop check failed during " + req.url.slice(8)));
      return res.end();
    }
    if (req.url === "/ready" && req.headers["content-length"] === "32") {
      let token = "";
      req.setEncoding("utf8").on("data", (part) => {
        token += part;
      });
      req.on("end", () => {
        if (/^[a-f0-9]{32}$/.test(token)) current.resolve(token);
        res.end();
      });
      return;
    }
  }
  res.writeHead(404).end();
});

async function check(previous) {
  expectedId = previous?.items[0].id;
  registration = Promise.withResolvers();
  const child = spawn(desktop, [project], {
    cwd: project,
    env,
    stdio: "ignore",
  });
  const exited = once(child, "exit");
  const timer = setTimeout(
    () => registration.reject(new Error("Desktop startup timeout")),
    sshFixture && previous ? 115000 : 45000,
  );
  try {
    const token = await Promise.race([
      registration.promise,
      exited.then(() => {
        throw new Error("Desktop exited before registration");
      }),
    ]);
    const descriptor = join(env.XDG_CACHE_HOME, "voktty/control.json");
    const endpoint = JSON.parse(await readFile(descriptor, "utf8"));
    assert.equal(endpoint.pid, child.pid);
    async function poll(batch, ...args) {
      const { stdout } = await execute(
        cli,
        [
          "memory",
          batch ? "ack" : "events",
          "reviewer",
          "--compaction-of",
          "worker",
          "--state-dir",
          state,
          "--json",
          ...(batch ? ["--batch", batch] : []),
          ...args,
        ],
        {
          cwd: project,
          timeout: 12000,
          env: {
            ...env,
            VOKTTY_AGENT_TOKEN: token,
            VOKTTY_SESSION_ID: "reader",
            VOKTTY_CONTROL_ADDR: endpoint.address,
            VOKTTY_CONTROL_TOKEN: endpoint.token,
          },
        },
      );
      return JSON.parse(stdout).result;
    }
    // The control listener becomes ready independently of team registration.
    let history;
    for (let attempt = 0; ; attempt++) {
      try {
        history = await poll(null, "--history");
        break;
      } catch (error) {
        if (attempt === 5 || error.killed) throw error;
        await delay(200 * (attempt + 1));
      }
    }
    if (previous) {
      assert.equal(history.items[0].id, previous.items[0].id);
      await assert.rejects(
        poll(previous.batch),
        (error) => JSON.parse(error.stderr).error.code === "memory_changed",
      );
    } else {
      assert.equal(history.retained, 0);
    }
    const page = await poll();
    assert.ok(page.batch);
    assert.equal(page.items.length, 1);
    assert.equal(page.items[0].kind, "compaction");
    assert.deepEqual(await poll(), page);
    if (previous) {
      assert.notEqual(page.batch, previous.batch);
      const latest = await poll(null, "--history", "--limit", "1");
      assert.equal(latest.retained, 2);
      assert.equal(latest.items[0].id, page.items[0].id);
      const older = await poll(null, "--history", "--cursor", latest.cursor);
      assert.equal(older.items[0].id, previous.items[0].id);
      assert.equal((await poll(page.batch)).acknowledged, true);
      assert.deepEqual((await poll()).items, []);
    }
    return page;
  } finally {
    clearTimeout(timer);
    registration = null;
    child.kill();
    const force = setTimeout(() => child.kill("SIGKILL"), 5000);
    try {
      await exited;
    } finally {
      clearTimeout(force);
    }
  }
}

try {
  await mkdir(project);
  await mkdir(state, { mode: 0o700, recursive: true });
  await execute(cli, ["memory", "init"], { cwd: project, env, timeout: 12000 });
  evidence = await prepareHandoff();
  server.listen(5173, "127.0.0.1");
  await once(server, "listening");
  await check(await check());
} finally {
  server.close();
  server.closeAllConnections();
  await rm(home, { recursive: true, force: true, maxRetries: 4, retryDelay: 100 });
}
console.log("Desktop restart, private history and acknowledgement checks passed");
