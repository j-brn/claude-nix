import { constants, Database } from "bun:sqlite";
import { createHash, randomBytes } from "node:crypto";
import { existsSync, mkdirSync, openSync, readdirSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { connect, createServer, type AddressInfo } from "node:net";
import { resolve } from "node:path";

type Child = ReturnType<typeof Bun.spawn>;
type Env = Record<string, string | undefined>;
type Side = "a" | "b";

interface Config {
	root: string;
	ports: Record<Side, number>;
	clients: { a: string; b: string; lock: string; off: string };
	hub: string;
	deviceId: string;
	caddyfile: string;
}

interface Worker {
	child: Child;
	url: string;
}

/** What is read of a worker's answer about its sync. */
interface SyncStatus {
	health: { state: string };
	quarantine: { count: number };
}

/** What is read of an operation the hub holds. */
interface Op {
	id: string;
	kind: string;
	origin_device_id: string;
	origin_local_id: string;
	deleted?: boolean;
	payload?: { project: string };
}

const USAGE = `usage: claude-mem-sync-test                          test the sync against a hub of its own
       claude-mem-sync-test live HUB_URL TOKEN_FILE  test it against a running hub, with entries it deletes again`;
const LIVE = "claude-mem-sync-test";
const JAIL_BEARER = "Bearer claude-jail";
const USER_ID = "claude-nix";
const SIDES = ["a", "b"] as const;
const OTHER = { a: "b", b: "a" } as const;
// `private_notes` is excluded in the client build, and the underscore is no wildcard.
const EXCLUDED = ["private_notes", "private_notes/worktree"];
const SIMILAR = ["private_notes-2", "private-notes/worktree"];

/**
 * Runs the command after it only while the driver lives, which holds the other end of stdin: a parent-death signal that
 * is requested after the parent's death never comes. Bash reads the user's bashrc when stdin is a socket.
 */
const WHILE_DRIVER_LIVES = [Bun.which("bash")!, "--norc", "-c", '! read -t 0 && exec "$@"', "bash"];

/** Kills the command after it when the driver dies; needs `stdin: "pipe"`. */
const TIED_TO_DRIVER = [Bun.which("setpriv")!, "--pdeathsig", "KILL", ...WHILE_DRIVER_LIVES];

const { root, ports, clients, ...programs }: Config = await Bun.file(process.argv[2]!).json();
const children = new Set<Child>();
const confined = new WeakSet<Child>();
let hubUrl = "";
let stopping = false;
let isLive = false;
/** Set while entries are deleted from the hub, which an interrupt must not cut short. */
let deleting = false;

class Failure extends Error {}

async function until(what: string, probe: () => unknown, want: unknown, seconds: number, log?: string): Promise<void> {
	const deadline = Date.now() + seconds * 1000;
	for (;;) {
		if (stopping) throw new Failure(`interrupted: ${what}`);
		const got = await Promise.resolve().then(probe).catch(String);
		if (Bun.deepEquals(got, want)) return;
		if (Date.now() >= deadline) {
			throw new Failure(`${what}\n  expected: ${JSON.stringify(want)}\n  got:      ${JSON.stringify(got)}${log ? `\n${logTail(log)}` : ""}`);
		}
		await Bun.sleep(250);
	}
}

async function check(what: string, probe: () => unknown, want: unknown, seconds = 0, log?: string): Promise<void> {
	await until(what, probe, want, seconds, log);
	console.log(`ok    ${what}`);
}

/**
 * The output of a process, and in test mode also the log a worker keeps in its data directory. In live mode the driver
 * reads nothing a worker could have replaced by a symlink or a FIFO.
 */
function logTail(name: string): string {
	const logs = `${root}/${name}/logs`;
	return [`${root}/${name}.log`, ...!isLive && existsSync(logs) ? readdirSync(logs).map((file) => `${logs}/${file}`) : []]
		.filter((file) => existsSync(file))
		.map((file) => `  end of ${file}:\n${readFileSync(file, "utf8").trimEnd().split("\n").slice(-20).map((line) => `    ${line.slice(0, 300)}`).join("\n")}`)
		.join("\n");
}

/** In a process group of its own, so that Ctrl-C leaves the processes alive that the cleanup needs; they die with the driver. */
function start(name: string, cmd: string[], env: Env): Child {
	const log = openSync(`${root}/${name}.log`, "a");
	const child = Bun.spawn([...TIED_TO_DRIVER, ...cmd], {
		env, cwd: root, stdin: "pipe", stdout: log, stderr: log, detached: true,
	});
	children.add(child);
	return child;
}

/** For a worker, signals the only child of its bwrap: bwrap exits after that child, but would not outlive a signal of its own. */
function signal(child: Child, name: NodeJS.Signals): void {
	if (child.exitCode !== null || child.signalCode !== null) return;
	const inner = confined.has(child) ? Number(readFileSync(`/proc/${child.pid}/task/${child.pid}/children`, "utf8")) : 0;
	if (inner) process.kill(inner, name);
	else child.kill(name);
}

async function stop(child: Child): Promise<void> {
	signal(child, "SIGTERM");
	const timer = setTimeout(() => signal(child, "SIGKILL"), 10_000);
	await child.exited;
	clearTimeout(timer);
	children.delete(child);
}

async function run(cmd: string[], env: Env = { PATH: process.env.PATH }): Promise<string> {
	const child = Bun.spawn([...TIED_TO_DRIVER, ...cmd], { env, cwd: root, stdin: "pipe", stdout: "pipe", stderr: "pipe" });
	const [out, err, code] = await Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited]);
	if (code !== 0) throw new Failure(`${cmd[0]} exited with ${code}\n${err || out}`);
	return out;
}

async function freePort(): Promise<number> {
	const server = createServer();
	await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
	const { port } = server.address() as AddressInfo;
	await new Promise((done) => server.close(done));
	return port;
}

/** Not through a symlink, which could lead out of the directory that the worker can write to. */
function open(data: string): Database {
	const db = new Database(`${root}/${data}/claude-mem.db`, constants.SQLITE_OPEN_READWRITE | constants.SQLITE_OPEN_NOFOLLOW);
	db.exec("PRAGMA busy_timeout = 15000");
	return db;
}

function query<T>(data: string, sql: string, ...params: (string | number)[]): T[] {
	const db = open(data);
	try {
		return db.query(sql).all(...params) as T[];
	} finally {
		db.close();
	}
}

function count(data: string, from: string, ...params: (string | number)[]): number {
	return query<{ n: number }>(data, `SELECT count(*) AS n FROM ${from}`, ...params)[0]!.n;
}

async function proxy(side: Side, tokenFile: string): Promise<Child> {
	const name = `proxy-${side}`;
	const credentials = `${root}/${name}`;
	if (!existsSync(credentials)) {
		mkdirSync(credentials);
		symlinkSync(tokenFile, `${credentials}/token`);
	}
	const served = () => existsSync(`${credentials}.log`) ? readFileSync(`${credentials}.log`, "utf8").split("serving initial configuration").length : 1;
	const before = served();
	const child = start(name, ["caddy", "run", "--adapter", "caddyfile", "--config", programs.caddyfile], {
		PATH: process.env.PATH,
		HOME: `${root}/home`,
		XDG_DATA_HOME: `${root}/home`,
		SSL_CERT_FILE: process.env.SSL_CERT_FILE,
		CLAUDE_MEM_SYNC_PORT: String(ports[side]),
		CLAUDE_MEM_SYNC_HUB_URL: hubUrl,
		CREDENTIALS_DIRECTORY: credentials,
	});
	await until(`the proxy listens on port ${ports[side]}`, () => served() > before, true, 20, name);
	return child;
}

/**
 * Starts a worker that sees only the store and its own data directory: its API needs no authentication, and any local
 * user can make it write CLAUDE.md files wherever it can write.
 */
async function worker(client: keyof Config["clients"], data: string, env: Env = {}): Promise<Worker> {
	const port = await freePort();
	const dir = `${root}/${data}`;
	// Every worker has PID 1 in its own namespace, so the file of an earlier one would look like its own.
	rmSync(`${dir}/worker.pid`, { force: true });
	const child = start(data, [
		"bwrap", "--unshare-all", "--share-net", "--die-with-parent", "--as-pid-1",
		"--ro-bind", "/nix/store", "/nix/store", "--dev", "/dev", "--tmpfs", "/tmp", "--dir", `${root}/home`, "--bind", dir, dir,
		"--ro-bind", `${root}/proc`, "/proc/self", "--setenv", "PATH", "/var/empty",
		...WHILE_DRIVER_LIVES, process.execPath, `${clients[client]}/plugin/scripts/worker-service.cjs`, "--daemon",
	], {
		PATH: process.env.PATH,
		HOME: `${root}/home`,
		CLAUDE_MEM_DATA_DIR: dir,
		CLAUDE_MEM_WORKER_HOST: "127.0.0.1",
		CLAUDE_MEM_WORKER_PORT: String(port),
		CLAUDE_MEM_CHROMA_ENABLED: "false",
		CLAUDE_MEM_TELEMETRY: "0",
		...env,
	});
	confined.add(child);
	const url = `http://127.0.0.1:${port}`;
	try {
		await until(`the worker of ${data} starts`, async () => (await fetch(`${url}/api/readiness`, { signal: AbortSignal.timeout(5000) })).ok, true, 60, data);
	} catch (error) {
		await stop(child);
		throw error;
	}
	return { child, url };
}

async function api<T>(worker: Worker, path: string, body?: unknown, method = body ? "POST" : "GET"): Promise<T> {
	const response = await fetch(worker.url + path, {
		method,
		headers: { "Content-Type": "application/json" },
		body: body ? JSON.stringify(body) : undefined,
		signal: AbortSignal.timeout(30_000),
	});
	const text = await response.text();
	if (!response.ok) throw new Failure(`${method} ${path} answered ${response.status}: ${text}`);
	return response.headers.get("Content-Type")?.includes("json") ? JSON.parse(text) : text as T;
}

const status = (worker: Worker) => api<SyncStatus>(worker, "/api/sync/status");
const save = (worker: Worker, project: string, title: string) => api(worker, "/api/memory/save", { project, title, text: title });

/** What a session requests at its start, which also pulls. */
const context = (worker: Worker, project: string) => api<string>(worker, `/api/context/inject?projects=${project}`);

/**
 * Creates the empty database every data directory starts from: rows from before a worker's first start are never sent.
 * Returns the URL the worker that creates it had.
 */
async function template(settings: Record<string, string> = {}): Promise<string> {
	mkdirSync(`${root}/home`);
	// Not every sandbox can mount a /proc, and the host's leads out of the worker's. Bun aborts without its stack in maps,
	// and stat is where it reads its memory usage.
	mkdirSync(`${root}/proc`);
	writeFileSync(`${root}/proc/maps`, "0-7fffffffffff rw-p 0 0:0 0 [stack]\n");
	writeFileSync(`${root}/proc/stat`, `0 (bun) S${" 0".repeat(49)}\n`);
	mkdirSync(`${root}/off`);
	writeFileSync(`${root}/off/settings.json`, JSON.stringify(settings));
	const off = await worker("off", "off", settings);
	await check("the build without sync is not configured", () => status(off), { configured: false }, 0, "off");
	await stop(off.child);

	return off.url;
}

/** Creates a data directory and returns its device id. */
async function dataDir(data: string, settings: Record<string, string> = {}): Promise<string> {
	const dir = `${root}/${data}`;
	mkdirSync(dir, { recursive: true });
	query("off", "VACUUM INTO ?", `${dir}/claude-mem.db`);
	writeFileSync(`${dir}/settings.json`, JSON.stringify(settings));
	await run([programs.deviceId, dir], { HOME: `${root}/home` });
	return JSON.parse(readFileSync(`${dir}/settings.json`, "utf8")).CLAUDE_MEM_CLOUD_SYNC_DEVICE_ID;
}

/** Writes two observations and a summary; `seeded` gives their titles. */
function seed(data: string, project: string, label: string, revision = 1): void {
	const now = Date.now();
	const at = new Date(now).toISOString();
	const session = `${project}-${data}`;
	query(data, `INSERT INTO sdk_sessions (content_session_id, memory_session_id, project, started_at, started_at_epoch)
		VALUES (?, ?, ?, ?, ?)`, session, session, project, at, now);
	for (const n of [1, 2]) {
		query(data, `INSERT INTO observations (memory_session_id, project, type, concepts, title, created_at, created_at_epoch, sync_rev)
			VALUES (?, ?, 'discovery', '["how-it-works"]', ?, ?, ?, ?)`, session, project, `${label} ${n}`, at, now, revision);
	}
	query(data, `INSERT INTO session_summaries (memory_session_id, project, request, created_at, created_at_epoch, sync_rev)
		VALUES (?, ?, ?, ?, ?, ?)`, session, project, `${label} summary`, at, now, revision);
}

const seeded = (label: string) => [`${label} 1`, `${label} 2`, `${label} summary`];

/** The titles in `data` that came from the device `origin`. */
function received(data: string, origin: string, project: string): string[] {
	return query<{ title: string }>(data, `
		SELECT title FROM observations WHERE origin_device_id = ?1 AND project = ?2
		UNION ALL SELECT request FROM session_summaries WHERE origin_device_id = ?1 AND project = ?2`, origin, project)
		.map((row) => row.title).sort();
}

/** Pulls into `side` and returns the titles it then holds from the device `origin`. */
async function pulled(side: Side, worker: Worker, origin: string, project: string): Promise<string[]> {
	await context(worker, project);
	return received(side, origin, project);
}

/**
 * Syncs marked entries both ways and deletes them again. Device ids and row ids are the same in every run: a hub keeps
 * a device for good and takes at most 64, and a run replaces, then deletes, what an interrupted one left behind.
 */
async function exchange(): Promise<void> {
	const hub = await fetch(`http://127.0.0.1:${ports.a}/v1/sync/status`, {
		headers: { Authorization: JAIL_BEARER, "X-User-Id": USER_ID },
		signal: AbortSignal.timeout(30_000),
	});
	await check("the hub accepts the token", () => hub.status, 200, 0, "proxy-a");
	const { epoch, head_seq: head } = await hub.json() as { epoch: string; head_seq: string };

	const workers: { a?: Worker; b?: Worker } = {};
	const seededSides: Side[] = [];
	const arrive = (side: Side, titles: string[], what: string) =>
		check(what, () => pulled(OTHER[side], workers[OTHER[side]]!, `${LIVE}-${side}`, LIVE), titles, 100, OTHER[side]);
	const failures: unknown[] = [];
	try {
		for (const side of SIDES) {
			const device = `${LIVE}-${side}`;
			await dataDir(side, { CLAUDE_MEM_CLOUD_SYNC_DEVICE_ID: device, CLAUDE_MEM_CLOUD_SYNC_DEVICE_NAME: device });
			// From the hub's current position, so that the worker does not download everything the hub holds.
			query(side, "INSERT INTO sync_state (k, v) VALUES ('epoch', ?), ('cursor', ?)", epoch, head);
			// The hub refuses a revision below the ones of earlier runs.
			seed(side, LIVE, `sync test ${side}`, Date.now());
			seededSides.push(side);
			workers[side] = await worker(side, side);
		}
		for (const side of SIDES) await arrive(side, seeded(`sync test ${side}`), `the entries of ${side} reach the other side with their origin`);
	} catch (error) {
		failures.push(error);
		console.log("failed or interrupted; deleting the entries from the hub, which can take minutes");
	}

	stopping = false;
	deleting = true;
	for (const side of seededSides) {
		try {
			if (failures.length > 0) {
				// A new worker uploads at once instead of at its next retry.
				if (workers[side]) await stop(workers[side].child);
				workers[side] = await worker(side, side);
			}
			for (const [path, table] of [["observation", "observations"], ["summary", "session_summaries"]]) {
				for (const { id } of query<{ id: number }>(side, `SELECT id FROM ${table} WHERE origin_device_id IS NULL`)) {
					await api(workers[side]!, `/api/${path}/${id}`, undefined, "DELETE");
				}
			}
			await check(`the hub confirms the deletion of the entries of ${side}`,
				() => count(side, "sync_entity_heads WHERE deleted = 1 AND origin_device_id = ?", `${LIVE}-${side}`), 3, 100, side);
		} catch (error) {
			failures.push(error, new Failure(`up to 3 entries of project ${LIVE}, device ${LIVE}-${side}, may remain on the hub `
				+ "and on the machines that sync with it; the next complete run deletes them"));
		}
	}
	deleting = false;
	if (failures.length > 0) throw new AggregateError(failures);
	for (const side of SIDES) await arrive(side, [], `the deletion of the entries of ${side} reaches the other side`);
	for (const side of SIDES) {
		await stop(workers[side]!.child);
		rmSync(`${root}/${side}`, { recursive: true });
	}
}

async function live(url: string, tokenFile: string): Promise<void> {
	if (!/^https:\/\/[A-Za-z0-9][A-Za-z0-9.-]*(:[0-9]+)?$/.test(url)) throw new Failure("HUB_URL must be https://HOST[:PORT] without a path");
	try {
		if (!readFileSync(tokenFile, "utf8").trim()) throw new Error("the file is empty");
	} catch (error) {
		throw new Failure(`cannot read a token from ${tokenFile}: ${(error as Error).message}`);
	}
	hubUrl = url;
	isLive = true;
	console.log(`This syncs six entries of project ${LIVE} between two temporary workers through ${url} and deletes them again.
It sends nothing else and downloads no older entry of the hub. Do not run it on two machines at the same time.
It leaves on the hub: the devices ${LIVE}-a and ${LIVE}-b and the deletion records of the entries, the same ones in every run,
and 12 more operations in its log, with the text of the entries. A machine that syncs with the hub keeps two empty sessions of project ${LIVE}.
While it runs, any local process can use the token through the ports ${ports.a} and ${ports.b}.
`);
	await template();
	for (const side of SIDES) await proxy(side, tokenFile);
	await exchange();
}

interface Hub {
	/** Requests that reached the TLS front of the hub. */
	seen: { device: string | null; probe: string | null; authorization: string | null }[];
	/** Devices the front answers with 401. */
	denied: Set<string>;
	tokenA: string;
	reset: () => Promise<string>;
	/** The operations the hub holds, in order. */
	ops: () => Promise<Op[]>;
	devices: () => Promise<number>;
}

async function startHub(): Promise<Hub> {
	writeFileSync(`${root}/san`, "subjectAltName=IP:127.0.0.1");
	const key = ["-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes"];
	for (const ca of ["ca", "other-ca"]) {
		await run(["openssl", "req", "-x509", ...key, "-subj", `/CN=${ca}`, "-days", "2", "-keyout", `${ca}.key`, "-out", `${ca}.pem`]);
	}
	await run(["openssl", "req", ...key, "-subj", "/CN=server", "-keyout", "server.key", "-out", "server.csr"]);
	await run(["openssl", "x509", "-req", "-in", "server.csr", "-CA", "ca.pem", "-CAkey", "ca.key", "-days", "2", "-extfile", "san", "-out", "server.pem"]);

	const [password, secret, tokenA, tokenB] = Array.from({ length: 4 }, () => randomBytes(24).toString("hex")) as [string, string, string, string];
	writeFileSync(`${root}/token-a`, `${tokenA}\n`);
	writeFileSync(`${root}/token-b`, `${tokenB}\n`);
	writeFileSync(`${root}/password`, password);
	const pgPort = String(await freePort());
	await run(["initdb", "-D", "pg", "-U", "hub", "-A", "scram-sha-256", "--pwfile=password", "--locale=C", "-E", "UTF8", "--no-sync"]);
	writeFileSync(`${root}/pg/pg_hba.conf`, "local all all trust\nhostssl all all 127.0.0.0/8 scram-sha-256\n");
	start("postgres", ["postgres", "-D", `${root}/pg`, "-p", pgPort, "-k", root, ...[
		"listen_addresses=127.0.0.1,127.0.0.2", "fsync=off", "ssl=on", `ssl_cert_file=${root}/server.pem`, `ssl_key_file=${root}/server.key`,
	].flatMap((setting) => ["-c", setting])], { PATH: process.env.PATH, LC_ALL: "C" });
	const psql = (sql: string) => run(["psql", "-h", root, "-p", pgPort, "-U", "hub", "-d", "postgres", "-XAtc", sql]);
	await until("Postgres starts", () => psql("SELECT 1"), "1\n", 30, "postgres");

	const env = (host: string, ca: string, port: number) => ({
		DATABASE_URL: `postgres://hub@${host}:${pgPort}/postgres`,
		PGPASSWORD: password,
		DATABASE_CA_FILE: `${root}/${ca}.pem`,
		HOST: "127.0.0.1",
		PORT: String(port),
		SYNC_TOKEN_SHA256: [tokenA, tokenB].map((token) => createHash("sha256").update(token).digest("hex")).join(" "),
		CMEM_INTERNAL_PROJECTOR_SECRET: secret,
	});
	for (const [name, host, ca, what, reason] of [
		["hub-other-ca", "127.0.0.1", "other-ca", "from another CA", /unable to verify|self.signed|unknown.*(ca|issuer)/i],
		["hub-other-host", "127.0.0.2", "ca", "for another host", /altname|does not match/i],
	] as const) {
		const child = start(name, [programs.hub], env(host, ca, await freePort()));
		await check(`the hub refuses to start with a Postgres certificate ${what}`,
			() => [child.exitCode, reason.test(readFileSync(`${root}/${name}.log`, "utf8"))], [1, true], 30, name);
	}
	const port = await freePort();
	const url = `http://127.0.0.1:${port}`;
	start("hub", [programs.hub], env("127.0.0.1", "ca", port));
	await check("the hub starts with the right one", async () => (await fetch(`${url}/health`, { signal: AbortSignal.timeout(5000) })).status, 200, 30, "hub");

	const seen: Hub["seen"] = [];
	const denied = new Set<string>();
	const front = Bun.serve({
		hostname: "127.0.0.1",
		port: 0,
		tls: { cert: Bun.file(`${root}/server.pem`), key: Bun.file(`${root}/server.key`) },
		async fetch(request) {
			const { pathname, search } = new URL(request.url);
			const device = request.headers.get("X-Device-Id");
			seen.push({ device, probe: request.headers.get("X-Probe"), authorization: request.headers.get("Authorization") });
			if (device && denied.has(device)) return Response.json({ code: "invalid_token" }, { status: 401 });
			const body = request.method === "POST" ? await request.arrayBuffer() : undefined;
			return fetch(url + pathname + search, { method: request.method, headers: request.headers, body, signal: AbortSignal.timeout(30_000) });
		},
	});
	hubUrl = `https://127.0.0.1:${front.port}`;
	process.env.SSL_CERT_FILE = `${root}/ca.pem`;
	return {
		seen,
		denied,
		tokenA,
		reset: () => run([programs.hub, "reset"], { PORT: String(port), CMEM_INTERNAL_PROJECTOR_SECRET: secret }),
		ops: async () => JSON.parse(await psql("SELECT coalesce(json_agg(body::json ORDER BY seq::int), '[]') FROM sync_ops")),
		devices: async () => Number(await psql("SELECT count(*) FROM sync_devices")),
	};
}

/** Sends a request exactly as written and returns the status of the answer. */
function send(target: string, headers: readonly string[], method = "GET"): Promise<number | string> {
	return new Promise((done) => {
		let answer = "";
		const socket = connect(ports.a, "127.0.0.1", () => {
			socket.write([`${method} ${target} HTTP/1.1`, "X-Probe: 1", `X-User-Id: ${USER_ID}`, ...headers, "", ""].join("\r\n"));
		});
		const finish = () => {
			socket.destroy();
			done(Number(answer.split(" ")[1]) || "no answer");
		};
		socket.on("data", (data) => {
			answer += data;
			if (answer.includes("\r\n")) finish();
		});
		socket.on("error", finish);
		socket.on("close", finish);
		socket.setTimeout(5000, finish);
	});
}

async function testProxy(hub: Hub): Promise<void> {
	const host = `Host: 127.0.0.1:${ports.a}`;
	const bearer = `Authorization: ${JAIL_BEARER}`;
	const wrong = "Authorization: Bearer wrong";
	const probes = () => hub.seen.filter(({ probe }) => probe).map(({ authorization }) => authorization);

	// The hub's own answers to a GET without a device id.
	for (const [path, answer] of [["status", 200], ["ops", 405], ["changes", 400]] as const) {
		await check(`the proxy forwards /v1/sync/${path}`, () => send(`/v1/sync/${path}`, [host, bearer]), answer, 0, "proxy-a");
	}
	await check("the proxy replaces the bearer with its token", probes, Array(3).fill(`Bearer ${hub.tokenA}`));

	for (const target of [
		"/internal/v1/sync/reset", "http://127.0.0.1/internal/v1/sync/reset", "/v1/sync/ws", "/health", "/",
		"/V1/sync/ops", "/v1/sync/OPS", "//v1/sync/ops", "/v1//sync/ops", "/v1/sync/ops/", "/v1/sync/ops;x",
		"/v1/sync%2fops", "/v1%2Fsync%2Fops", "/v1/sync/ops%2f", "/v1/sync/%6fps", "/v1/sync/ops%3f",
		"/v1/sync/../sync/ops", "/v1/sync/x/../ops", "/v1/sync/%2e%2e/sync/ops", "/v1/sync/ops/../../../internal/v1/sync/reset",
	]) {
		await check(`the proxy answers 404 for ${target}`, () => send(target, [host, bearer]), 404, 0, "proxy-a");
	}
	for (const [what, headers] of Object.entries({
		"no bearer": [host],
		"a wrong bearer": [host, wrong],
		"the right bearer before a wrong one": [host, bearer, wrong],
		"the right bearer after a wrong one": [host, wrong, bearer],
		"a foreign Host": ["Host: evil.example", bearer],
		"a foreign Host with the port": [`Host: evil.example:${ports.a}`, bearer],
		"a WebSocket upgrade": [host, bearer, "Connection: Upgrade", "Upgrade: websocket", "Sec-WebSocket-Version: 13", "Sec-WebSocket-Key: MDEyMzQ1Njc4OWFiY2RlZg=="],
		"an upgrade to h2c": [host, bearer, "Connection: Upgrade, HTTP2-Settings", "Upgrade: h2c", "HTTP2-Settings: AAMAAABkAAQAAP__"],
	})) {
		await check(`the proxy answers 404 for ${what}`, () => send("/v1/sync/status", headers), 404, 0, "proxy-a");
	}
	await check("the proxy answers 404 for TRACE", () => send("/v1/sync/ops", [host, bearer], "TRACE"), 404, 0, "proxy-a");
	await check("none of the refused requests reaches the hub", () => probes().length, 3);
	await check("the hub answers 401 for an unknown token", async () => (await fetch(`${hubUrl}/v1/sync/status`, {
		headers: { Authorization: "Bearer unknown", "X-User-Id": USER_ID },
		tls: { ca: Bun.file(`${root}/ca.pem`) },
		signal: AbortSignal.timeout(30_000),
	})).status, 401, 0, "hub");
}

/**
 * Holds the write lock while the worker uploads, which it does as soon as its pause ends: for longer than its busy
 * timeout of 5 s, but not for so long that a quarantine fails too.
 */
async function uploadIntoLock(hub: Hub, lock: Worker, device: string, queue: () => unknown): Promise<void> {
	hub.denied.add(device);
	await until("the worker pauses on a 401", async () => (await status(lock)).health.state, "auth_paused", 10, "lock");
	await queue();
	const db = open("lock");
	db.exec("BEGIN IMMEDIATE");
	hub.denied.delete(device);
	await status(lock);
	await Bun.sleep(7500);
	db.exec("COMMIT");
	db.close();
}

async function testLock(hub: Hub): Promise<void> {
	const device = await dataDir("lock");
	const lock = await worker("lock", "lock");
	const outcome = async () => {
		const { health, quarantine } = await status(lock);
		const lost = count("lock", "observations WHERE synced_at = -1") + count("lock", "session_summaries WHERE synced_at = -1");
		return { upload: health.state, quarantined: quarantine.count, lost };
	};

	await uploadIntoLock(hub, lock, device, () => seed("lock", "locked", "locked"));
	await check("rows that meet a locked database stay queued", outcome, { upload: "failing", quarantined: 0, lost: 0 }, 10, "lock");
	// The private prompt keeps the worker from starting an agent.
	await uploadIntoLock(hub, lock, device, () => api(lock, "/api/sessions/init", {
		contentSessionId: "locked", project: "locked", prompt: "<private>x</private>", customTitle: "locked title",
	}));
	await check("a title that meets a locked database stays queued", outcome, { upload: "failing", quarantined: 0, lost: 0 }, 10, "lock");
	await check("the rows and the title arrive after the lock",
		async () => (await hub.ops()).filter((op) => op.origin_device_id === device).map((op) => op.kind).sort(),
		["mutation", "observation", "observation", "summary"], 100, "lock");
	await stop(lock.child);
}

async function testOffline(b: Worker, proxyB: Child, arrived: () => Promise<boolean>): Promise<void> {
	await stop(proxyB);
	await check("a context request succeeds without the proxy", async () => (await context(b, "shared")).includes("from b 1"), true, 0, "b");
	await save(b, "shared", "from b, offline");
	await check("a write without the proxy is stored", () => count("b", "observations WHERE title = 'from b, offline' AND synced_at IS NULL"), 1, 0, "b");
	await until("the upload fails", async () => (await status(b)).health.state, "failing", 20, "b");
	await proxy("b", `${root}/token-b`);
	await check("the write arrives after a restart of the proxy", arrived, true, 100, "b");
}

/** Runs the client on databases it is not built for, which it must not sync. */
async function testStrays(hub: Hub): Promise<void> {
	const strays: string[] = [];
	for (const [what, data, env] of [
		["CLAUDE_MEM_DATA_DIR", "stray", {}],
		["HOME", "stray-home/.claude-mem", { CLAUDE_MEM_DATA_DIR: undefined, HOME: `${root}/stray-home` }],
	] as const) {
		strays.push(await dataDir(data));
		seed(data, "stray", "stray");
		const stray = await worker("a", data, env);
		await check(`a database that ${what} names is not synced`, () => status(stray), { configured: false }, 0, data);
		await save(stray, "stray", "stray, saved");
		await stop(stray.child);
	}
	await check("no request came from a stray database", () => hub.seen.filter(({ device }) => strays.includes(device ?? "")), []);
}

/** The entities of `side` that belong on the hub. */
function native(side: Side): string[] {
	return query<{ entity: string }>(side, `
		SELECT 'observation ' || id AS entity FROM observations WHERE origin_device_id IS NULL AND project NOT IN (?1, ?2)
		UNION ALL SELECT 'summary ' || id FROM session_summaries WHERE origin_device_id IS NULL AND project NOT IN (?1, ?2)`, ...EXCLUDED)
		.map((row) => row.entity).sort();
}

async function uploaded(hub: Hub, device: string): Promise<string[]> {
	return (await hub.ops())
		.filter((op) => op.origin_device_id === device && op.kind !== "mutation")
		.map((op) => `${op.kind} ${op.origin_local_id}`).sort();
}

const quarantined = () => count("a", "sync_dead_letter") + count("b", "sync_dead_letter");

async function testPromptDeletion(a: Worker): Promise<void> {
	const [prompt] = query<{ id: number }>("a", "SELECT id FROM user_prompts WHERE prompt_text = 'a prompt'");
	await check("the prompt is stored in A", () => prompt !== undefined, true);
	const answer = await api<{ entity_rev: string | null }>(a, `/api/prompt/${prompt!.id}`, undefined, "DELETE");
	await check("its deletion is local and queues nothing for the hub",
		() => [answer.entity_rev, count("a", "user_prompts"), count("a", "sync_content_outbox WHERE kind = 'prompt'")], [null, 0, 0]);
}

async function testSelection(hub: Hub, device: string): Promise<void> {
	const ops = await hub.ops();
	const held = JSON.stringify(ops);
	await check("the hub holds the title of the session", () => held.includes("a title"), true);
	await check("the hub holds no row of an excluded project or its worktrees, and those of similar names",
		() => [...new Set(ops.flatMap((op) => op.origin_device_id === device && op.payload ? [op.payload.project] : []))].sort(),
		["shared", ...SIMILAR].sort());
	for (const absent of ["a prompt", '"kind":"prompt"', "set_prompt_session", "stray"]) {
		await check(`the hub holds nothing with ${absent}`, () => held.includes(absent), false);
	}
}

/** Syncs rows of every kind between A, which has two workers, and B. */
async function testSync(hub: Hub, proxyB: Child, hostile: Record<string, string>): Promise<void> {
	// This provider names the session itself, which is what queues the repair of its prompts; its endpoint is patched out.
	const settings = { ...hostile, CLAUDE_MEM_PROVIDER: "gemini", CLAUDE_MEM_GEMINI_API_KEY: "unused" };
	const env = { ...hostile, CLAUDE_MEM_CLOUD_SYNC_DEVICE_ID: "elsewhere" };
	const devices = { a: await dataDir("a", settings), b: await dataDir("b", settings) };
	const a = await worker("a", "a", env);
	const a2 = await worker("a", "a", env);
	const b = await worker("b", "b", env);
	const inA = () => pulled("a", a, devices.b, "shared");
	const inB = () => pulled("b", b, devices.a, "shared");

	for (const project of [...EXCLUDED, ...SIMILAR]) seed("a", project, project);
	seed("a", "shared", "from a");
	seed("b", "shared", "from b");
	await api(a, "/api/sessions/init", { contentSessionId: "prompted", project: "shared", prompt: "a prompt", customTitle: "a title" });
	await until("the session of the prompt gets its id",
		() => count("a", "sdk_sessions WHERE content_session_id = 'prompted' AND memory_session_id IS NOT NULL"), 1, 20, "a");
	await Promise.all([
		save(a, "shared", "from a, first worker"), save(a2, "shared", "from a, second worker"), save(b, "shared", "from b, saved"),
	]);
	const fromA = [...seeded("from a"), "from a, first worker", "from a, second worker"];
	const fromB = [...seeded("from b"), "from b, saved"];
	await check("the rows of A arrive in B with A's origin", inB, fromA.toSorted(), 60, "b");
	await check("the rows of B arrive in A with B's origin", inA, fromB.toSorted(), 60, "a");
	await check("two workers on A upload each entity once", () => uploaded(hub, devices.a), native("a"), 10, "a");
	await check("nothing is in quarantine", quarantined, 0, 0, "a");
	await testPromptDeletion(a);

	const slow = await Promise.allSettled([
		testLock(hub),
		testOffline(b, proxyB, async () => (await inA()).includes("from b, offline")),
	]);
	const failures = slow.flatMap((result) => result.status === "rejected" ? [result.reason] : []);
	if (failures.length > 0) throw new AggregateError(failures);
	await testSelection(hub, devices.a);

	const { epoch } = JSON.parse(await hub.reset());
	for (const [side, worker] of [["a", a], ["b", b]] as const) {
		await until("the worker notices the reset", async () => {
			await context(worker, "shared");
			return query<{ v: string }>(side, "SELECT v FROM sync_state WHERE k = 'epoch'")[0]?.v;
		}, epoch, 20, side);
		await save(worker, "shared", `from ${side}, after the reset`);
		await check(`${side.toUpperCase()} uploads everything again after a reset`, () => uploaded(hub, devices[side]), native(side), 60, side);
	}
	await check("B holds every row of A once", inB, [...fromA, "from a, after the reset"].sort(), 60, "b");
	await check("A holds every row of B once", inA, [...fromB, "from b, offline", "from b, after the reset"].sort(), 60, "a");
	await check("nothing is in quarantine after the reset", quarantined, 0, 0, "a");
}

async function test(): Promise<void> {
	const caught: string[] = [];
	const trap = createServer((socket) => {
		socket.on("error", () => {});
		socket.once("data", (data) => {
			caught.push(String(data).split("\r\n")[0]!);
			socket.destroy();
		});
	});
	await new Promise<void>((done) => trap.listen(0, "127.0.0.1", done));
	const elsewhere = `http://127.0.0.1:${(trap.address() as AddressInfo).port}`;
	const hostile = {
		CLAUDE_MEM_CLOUD_SYNC_TOKEN: "elsewhere",
		CLAUDE_MEM_CLOUD_SYNC_USER_ID: "elsewhere",
		CLAUDE_MEM_CLOUD_SYNC_HUB_URL: elsewhere,
		CLAUDE_MEM_CLOUD_SYNC_WS: "true",
		...Object.fromEntries(["http_proxy", "https_proxy", "all_proxy"].flatMap((name) => [[name, elsewhere], [name.toUpperCase(), elsewhere]])),
	};

	const off = await template(hostile);
	const hub = await startHub();
	await proxy("a", `${root}/token-a`);
	const proxyB = await proxy("b", `${root}/token-b`);
	await testProxy(hub);

	await exchange();
	await exchange();
	await check("two live runs leave two devices on the hub", hub.devices, 2);
	await check("two live runs leave six deleted entries on the hub",
		async () => Object.values(Object.fromEntries((await hub.ops()).map((op) => [op.id, op.deleted]))), Array(6).fill(true));

	await testStrays(hub);
	await testSync(hub, proxyB, hostile);
	// The build without sync leaves proxy variables alone, and the probes of its own API follow them.
	await check("nothing reached the address in the environment and settings.json",
		() => caught.filter((line) => !line.split(" ")[1]?.startsWith(`${off}/api/`)), []);
}

async function main(args: string[]): Promise<void> {
	if (args.length !== 0 && (args.length !== 3 || args[0] !== "live")) throw new Failure(USAGE);
	process.umask(0o077);
	try {
		mkdirSync(root);
	} catch (error) {
		throw new Failure(`cannot create ${root}: ${(error as Error).message}\nIf no other run is active, remove it.`);
	}
	for (const signal of ["SIGINT", "SIGTERM", "SIGHUP"] as const) process.on(signal, () => { stopping = !deleting; });
	try {
		await (args.length === 0 ? test() : live(args[1]!, resolve(args[2]!)));
	} finally {
		await Promise.allSettled([...children].map(stop));
		rmSync(root, { recursive: true, force: true });
	}
}

function report(error: unknown): void {
	if (error instanceof AggregateError) error.errors.forEach(report);
	else console.error(`FAIL  ${(error instanceof Failure ? error.message : Bun.inspect(error)).replace(/[^\P{Cc}\n\t]/gu, "")}`);
}

const started = Date.now();
try {
	await main(process.argv.slice(3));
	console.log(`passed in ${Math.round((Date.now() - started) / 1000)} s`);
	process.exit(0);
} catch (error) {
	report(error);
	process.exit(1);
}
