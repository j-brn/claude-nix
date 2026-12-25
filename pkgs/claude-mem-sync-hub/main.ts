import { createHash, X509Certificate } from "node:crypto";
import { readFileSync } from "node:fs";
import { AUTH_CACHE_TTL_MAX_SECONDS, AUTH_CACHE_TTL_MIN_SECONDS, loadEnv } from "./src/env";
import { startSyncApi } from "./src/index";

// The client build in profile/claude-mem.nix pins the same id.
const USER_ID = "claude-nix";

function fail(message: string): never {
	console.error(`claude-mem-sync-hub: ${message}`);
	process.exit(1);
}

function required(name: string): string {
	return process.env[name]?.trim() || fail(`${name} is required`);
}

function port(): string {
	const value = required("PORT");
	if (!/^[1-9][0-9]{0,4}$/.test(value) || Number(value) > 65535) fail("PORT must be an integer from 1 to 65535");
	return value;
}

function projectorSecret(): string {
	const secret = required("CMEM_INTERNAL_PROJECTOR_SECRET");
	if (!/^[\x21-\x7e]{32,}$/.test(secret)) {
		fail("CMEM_INTERNAL_PROJECTOR_SECRET must be at least 32 printable ASCII characters without spaces");
	}
	return secret;
}

function tokenHashes(): Set<string> {
	const hashes = required("SYNC_TOKEN_SHA256").split(/[\s,]+/).filter(Boolean);
	if (hashes.length === 0 || !hashes.every((hash) => /^[0-9a-f]{64}$/.test(hash))) {
		fail("SYNC_TOKEN_SHA256 must list SHA-256 hashes of 64 lowercase hex digits");
	}
	return new Set(hashes);
}

function checkDatabase(): void {
	const raw = required("DATABASE_URL");
	const url = URL.canParse(raw) ? new URL(raw) : null;
	if (!url || !/^postgres(ql)?:$/.test(url.protocol) || !url.hostname) {
		fail("DATABASE_URL must be a postgres:// URL with a host");
	}
	if (url.password) fail("DATABASE_URL must not contain a password; set PGPASSWORD");
	required("PGPASSWORD");
	const caFile = required("DATABASE_CA_FILE");
	try {
		new X509Certificate(readFileSync(caFile));
	} catch {
		fail("DATABASE_CA_FILE must name a readable PEM certificate file");
	}
}

/** Stands in for the token verifier and the projector that upstream runs on cmem.ai. */
function startCmemStandIn(hashes: Set<string>, secret: string): ReturnType<typeof Bun.serve> {
	const denied = (): Response => Response.json({ error: "denied" }, { status: 401 });
	return Bun.serve({
		hostname: "127.0.0.1",
		port: 0,
		routes: {
			"/verify": {
				GET(request) {
					const token = (request.headers.get("Authorization") ?? "").replace(/^Bearer /, "");
					const hash = createHash("sha256").update(token).digest("hex");
					return hashes.has(hash) ? Response.json({ userId: USER_ID }) : denied();
				},
			},
			"/project": {
				async POST(request) {
					if (request.headers.get("Authorization") !== `Bearer ${secret}`) return denied();
					const body = await request.json().catch(() => null);
					const epoch = body?.epoch;
					const through_seq = body?.through_seq;
					if (typeof epoch !== "string" || typeof through_seq !== "string") {
						return Response.json({ error: "epoch and through_seq must be strings" }, { status: 400 });
					}
					return Response.json({ protocol_version: 1, epoch, projected_through_seq: through_seq });
				},
			},
		},
		fetch: () => Response.json({ error: "not found" }, { status: 404 }),
	});
}

async function serve(): Promise<void> {
	checkDatabase();
	// reset connects to 127.0.0.1.
	if (!["127.0.0.1", "0.0.0.0"].includes(required("HOST"))) fail("HOST must be 127.0.0.1 or 0.0.0.0");
	port();
	const ttl = process.env.AUTH_CACHE_TTL_SECONDS?.trim();
	if (ttl && (!/^[1-9][0-9]*$/.test(ttl) || Number(ttl) < AUTH_CACHE_TTL_MIN_SECONDS || Number(ttl) > AUTH_CACHE_TTL_MAX_SECONDS)) {
		fail(`AUTH_CACHE_TTL_SECONDS must be an integer from ${AUTH_CACHE_TTL_MIN_SECONDS} to ${AUTH_CACHE_TTL_MAX_SECONDS}`);
	}
	const standIn = startCmemStandIn(tokenHashes(), projectorSecret());
	const app = await startSyncApi(loadEnv({
		...process.env,
		TOKEN_VERIFY_URL: `http://127.0.0.1:${standIn.port}/verify`,
		INTERNAL_PROJECTOR_URL: `http://127.0.0.1:${standIn.port}/project`,
	}));
	const stop = async (): Promise<void> => {
		await app.stop();
		await standIn.stop(true);
		process.exit(0);
	};
	process.once("SIGTERM", stop);
	process.once("SIGINT", stop);
	console.log(`claude-mem-sync-hub: listening on ${app.url}`);
}

async function reset(): Promise<void> {
	const response = await fetch(`http://127.0.0.1:${port()}/internal/v1/sync/reset`, {
		method: "POST",
		headers: { Authorization: `Bearer ${projectorSecret()}` },
		body: JSON.stringify({ protocol_version: 1, user_id: USER_ID }),
		signal: AbortSignal.timeout(30_000),
	});
	const result = await response.text();
	if (!response.ok) fail(`reset failed with status ${response.status}: ${result}`);
	console.log(result);
}

const args = process.argv.slice(2);
if (args.length > 1 || (args.length === 1 && args[0] !== "reset")) fail("usage: claude-mem-sync-hub [reset]");
try {
	await (args.length === 0 ? serve() : reset());
} catch (error) {
	fail(error instanceof Error ? error.message : String(error));
}
