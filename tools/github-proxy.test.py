"""Runs the proxy of claude.githubMcp against the stand-in for GitHub of gh-proxy.test.py.

usage: github-proxy.test.py GH_PROXY_TEST CADDYFILE UNIT_JSON
Needs the same surroundings as gh-proxy.test.py.
"""

import errno
import importlib.util
import json
import re
import socket
import sys
from collections.abc import Iterable
from pathlib import Path

spec = importlib.util.spec_from_file_location("gh_proxy", sys.argv[1])
stand_in = importlib.util.module_from_spec(spec)
spec.loader.exec_module(stand_in)
stand_in.state = Path.home() / ".local/state/claude-github"
stand_in.sock = stand_in.state / "sock"

HOST = "api.github.com"
SHA = "0123456789abcdef0123456789abcdef01234567"
VERSION = "X-GitHub-Api-Version: 2026-03-10"
RUNS = "/repos/acme/app/actions/runs"
WORKFLOWS = "/repos/acme/app/actions/workflows"
COMMITS = "/repos/acme/app/commits"
# What GitHub serves below the commit of a ref.
COMMIT_ENDPOINTS = ["branches-where-head", "check-runs", "check-suites", "comments", "pulls", "status", "statuses"]

# What the Caddyfile lets through. A rule that is added there has to be added here too.
RULES = [
    "pull GET pulls/[1-9][0-9]*",
    "commit GET commits/[A-Za-z0-9._@+-]+(/[A-Za-z0-9._@+-]+)*",
    "workflow GET actions/workflows/[A-Za-z0-9_-][A-Za-z0-9._-]*[.]ya?ml",
    "runs GET actions/runs[?]head_sha=[0-9a-f]{40}(&per_page=[1-9][0-9]*&page=[1-9][0-9]*)?",
    "run GET actions/runs/[1-9][0-9]*",
    "jobs GET actions/runs/[1-9][0-9]*/jobs([?]per_page=[1-9][0-9]*&page=[1-9][0-9]*)?",
    "merge PUT pulls/[1-9][0-9]*/merge",
    "dispatch POST actions/workflows/[A-Za-z0-9_-][A-Za-z0-9._-]*[.]ya?ml/dispatches",
    "change POST actions/runs/[1-9][0-9]*/(rerun|rerun-failed-jobs|cancel)",
]
PASSED = {
    "GET": [
        "/repos/acme/app/pulls/1",
        "/repos/acme/app/pulls/90210",
        f"{COMMITS}/{SHA}",
        f"{COMMITS}/main",
        f"{COMMITS}/heads/feature/a_b-1.x",
        f"{COMMITS}/dependabot/npm/@types/node-1.2+3",
        f"{COMMITS}/...",
        f"{COMMITS}/status",
        f"{COMMITS}/feature/status-page",
        f"{WORKFLOWS}/ci.yml",
        f"{WORKFLOWS}/a.b_c-d.yaml",
        f"{RUNS}?head_sha={SHA}",
        f"{RUNS}?head_sha={SHA}&per_page=100&page=2",
        f"{RUNS}/123456789012",
        f"{RUNS}/7/jobs",
        f"{RUNS}/7/jobs?per_page=100&page=1",
        # Names at the edge of what GitHub allows.
        f"/repos/{'a' * 39}/{'r' * 100}/pulls/1",
        "/repos/a/.github/pulls/1",
        "/repos/a-b-c/.../pulls/1",
        "/repos/mona_octo/_-./pulls/1",
    ],
    "PUT": ["/repos/acme/app/pulls/1/merge"],
    "POST": [
        f"{WORKFLOWS}/ci.yml/dispatches",
        f"{RUNS}/7/rerun",
        f"{RUNS}/7/rerun-failed-jobs",
        f"{RUNS}/7/cancel",
    ],
}
METHODS = [
    "GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS", "TRACE", "CONNECT", "PROPFIND", "QUERY", "get", "put", "Post",
]
# The server of Go answers what is no valid request with 400 before the Caddyfile counts.
REFUSALS = (400, 403)

REFUSED_TARGETS = {
    "GET": [
        "/", "*", "/repos", "/repos/acme/app", "/repos/acme/app/pulls", "/repos/acme/app/commits", "/user", "/graphql", "/zen",
        "/repos/acme/app/contents/README.md", "/repos/acme/app/git/refs/heads/main", "/repos/acme/app/actions/secrets",
        "/repos/acme/app/pulls/1/merge", "/repos/acme/app/pulls/1/files", "/repos/acme/app/pulls/1/commits/main",
        "/repositories/1/pulls/1", "/repos/app/pulls/1", "/repos/acme/app/x/pulls/1", "/repos//app/pulls/1", "/repos/acme//pulls/1",
        *(f"/repos/acme/app/pulls/{number}" for number in ["0", "01", "-1", "+1", "1.0", "1e3", "0x1", "a", "1a", "1.json", "", "١"]),
        *(f"/repos/{owner}/app/pulls/1" for owner in [
            ".", "..", "-a", "a-", "a--b", "a.b", "_a", "a_", "a_b_c", "a_-b", "a-_b", "a~b", "@a", "a:b", "a" * 40, "a" * 36 + "_bcd",
        ]),
        *(f"/repos/acme/{repository}/pulls/1" for repository in [
            ".", "..", "a~b", "a+b", "a:b", "a@b", "a,b", "a b", "r" * 101,
        ]),
        "/repos/acme/app/../../other/app/pulls/1", "/repos/acme/app/./pulls/1", "/x/../repos/acme/app/pulls/1",
        "/./repos/acme/app/pulls/1",

        f"{COMMITS}/", f"{COMMITS}/main/", f"{COMMITS}//main", f"{COMMITS}/a//b", f"{COMMITS}/.", f"{COMMITS}/..", f"{COMMITS}/a/..",
        f"{COMMITS}/../pulls", f"{COMMITS}/a/./b", f"{COMMITS}/a/../../contents/x", f"{COMMITS}/main?per_page=1", f"{COMMITS}/main?",
        *(f"{COMMITS}/a{character}b" for character in "#?&;,:=~!$'()*[]{}|\\^`\"<> é"), f"{COMMITS}?sha=main",
        *(f"{COMMITS}/{ref}/{endpoint}" for ref in [SHA, "main", "heads/a"] for endpoint in COMMIT_ENDPOINTS),

        WORKFLOWS, f"{WORKFLOWS}/", f"{WORKFLOWS}/1", f"{WORKFLOWS}/.ci.yml", f"{WORKFLOWS}/.yml", f"{WORKFLOWS}/..yml",
        f"{WORKFLOWS}/ci", f"{WORKFLOWS}/ci.YML", f"{WORKFLOWS}/ci.yml.txt", f"{WORKFLOWS}/a/ci.yml", f"{WORKFLOWS}/../ci.yml",
        f"{WORKFLOWS}/ci.yml/runs", f"{WORKFLOWS}/ci.yml/dispatches", f"{WORKFLOWS}/ci@1.yml", f"{WORKFLOWS}/cixyml",

        RUNS, *(f"{RUNS}{query}" for query in [
            "?", "?head_sha=", f"?head_sha={SHA[:-1]}", f"?head_sha={SHA}0", f"?head_sha={SHA.upper()}", "?head_sha=main",
            f"?HEAD_SHA={SHA}", f"?head_sha[]={SHA}", f"??head_sha={SHA}", f"/?head_sha={SHA}", "?branch=main",
            f"?branch=main&head_sha={SHA}", f"?head_sha={SHA}&head_sha={SHA}", f"?head_sha={SHA}&event=push", f"?head_sha={SHA};event=push",
            f"?head_sha={SHA}&page=1", f"?head_sha={SHA}&per_page=100", "?per_page=100&page=1", f"?per_page=100&page=1&head_sha={SHA}",
            f"?head_sha={SHA}&page=1&per_page=100", f"?head_sha={SHA}&per_page=0&page=1", f"?head_sha={SHA}&per_page=100&page=01",
            f"?head_sha={SHA}&per_page=100&page=1&page=2",
        ]),
        *(f"{RUNS}/{rest}" for rest in [
            "0", "7?per_page=100&page=1", "7/logs", "7/approve", "7/rerun", "7/cancel", "7/attempts/1/jobs", "7/timing",
            "7/jobs/1",
            "7/jobs?filter=all", "7/jobs?page=1", "7/jobs?per_page=100", "7/jobs?page=1&per_page=100",
        ]),
    ],
    "PUT": [
        "/repos/acme/app/pulls/1", "/repos/acme/app/pulls/0/merge", "/repos/acme/app/pulls/1/merge-async",
        "/repos/acme/app/pulls/1/update-branch", "/repos/acme/app/pulls/1/../2/merge", "/repos/acme/app/contents/a",
        f"{WORKFLOWS}/ci.yml/enable", f"{WORKFLOWS}/ci.yml/disable",
    ],
    "POST": [
        "/repos/acme/app/pulls", "/repos/acme/app/merges", "/repos/acme/app/merge-upstream", "/repos/acme/app/git/refs",
        "/repos/acme/app/issues", "/repos/acme/app/issues/1/comments", "/graphql", "/repos/acme/app/dispatches",
        f"{WORKFLOWS}/1/dispatches", f"{WORKFLOWS}/a/ci.yml/dispatches", "/repos/acme/app/actions/jobs/7/rerun",
        f"{COMMITS}/{SHA}/comments",
        *(f"{RUNS}/{rest}" for rest in [
            "7", "0/rerun", "7/approve", "7/force-cancel", "7/deployment_protection_rule", "7/pending_deployments",
        ]),
    ],
    "PATCH": ["/repos/acme/app/git/refs/heads/main", "/repos/acme/app/git/refs/heads/feature/a", "/repos/acme/app/pulls/1"],
}


def request(method: str, target: str, *headers: str, host: str = HOST, body: str = "") -> int:
    head = [f"{method} {target} HTTP/1.1", f"Host: {host}", VERSION, *headers, f"Content-Length: {len(body)}", "Connection: close"]

    return stand_in.send("\n".join([*head, "", body]))


def check_refused(
    what: str, requests: Iterable[tuple[str, str]], *headers: str, host: str = HOST, wants: tuple[int, ...] = (403,),
) -> None:
    """Checks that each request, given as method and target, is refused and that nothing of it arrives."""
    passed = []

    for method, target in requests:
        status = request(method, target, *headers, host=host)

        if status not in wants or stand_in.reached:
            passed.append((method, target, status, [entry.get("line") for entry in stand_in.reached]))
            stand_in.reached.clear()

    stand_in.check(f"refused: {what}", passed, [])


def check_arrived(what: str, line: str, body: str = "") -> None:
    """Checks that exactly this request arrived, with the token and the fixed headers and no other."""
    want = {
        "host": HOST, "authorization": f"Bearer {stand_in.TOKEN}", "user-agent": "claude-github-proxy",
        "accept": "application/vnd.github+json", "content-type": "application/json", "x-github-api-version": "2026-03-10",
    }

    if body or line.startswith(("POST", "PUT")):
        want["content-length"] = str(len(body))

    entries = [
        (entry["server_name"], entry["line"], sorted((name.lower(), value) for name, value in entry["headers"]), entry["body"])
        for entry in stand_in.reached
    ]
    stand_in.reached.clear()
    stand_in.check(what, entries, [(HOST, f"{line} HTTP/1.1", sorted(want.items()), body)])


def listed() -> list[tuple[str, str]]:
    return [(method, target) for method, targets in PASSED.items() for target in targets]


def check_rules(caddyfile: str) -> None:
    text = Path(caddyfile).read_text(encoding="utf-8")
    rules = re.findall(r"^\s*import (.*)$", text, re.MULTILINE)
    stand_in.check("the Caddyfile holds exactly the expected rules", rules, [f"pass {rule}" for rule in RULES])
    stand_in.check("  and passes requests in one place", text.count("reverse_proxy"), 1)


def check_admin_port() -> None:
    with socket.socket() as connection:
        stand_in.check("no admin port is open", connection.connect_ex(("127.0.0.1", 2019)), errno.ECONNREFUSED)


def check_listed_requests() -> None:
    for method, target in listed():
        body = "" if method == "GET" else '{"sha":"%2F"}'
        stand_in.check(f"{method} {target}", request(method, target, body=body), 200)
        check_arrived("  arrives as sent, with the token", f"{method} {target}", body)

    stand_in.check("a redirect is passed on", request("GET", "/repos/acme/moved/pulls/1"), 302)
    check_arrived("  and not followed", "GET /repos/acme/moved/pulls/1")


def check_headers() -> None:
    method, target = "POST", f"{RUNS}/7/cancel"
    tricks = [
        "Authorization: Bearer mine", "aUTHORIZATION: token mine", "Proxy-Authorization: Basic mine", "Cookie: a=b",
        "X-HTTP-Method-Override: DELETE", "X-HTTP-Method: DELETE", "X-Method-Override: DELETE", "x_http_method_override: DELETE",
        "Content-Type: application/x-www-form-urlencoded", "X-Original-URL: /user", "X-Rewrite-URL: /user",
        "X-Forwarded-Host: evil.example.com", "X-Forwarded-For: 1.2.3.4", "Forwarded: host=evil", "X-GitHub-OTP: 1", "Accept: text/html",
        "User-Agent: mine", "Connection: Authorization",
    ]

    for trick in tricks:
        stand_in.check(f"a request with {trick}", request(method, target, trick, body="_method=DELETE"), 200)
        check_arrived("  arrives without it", f"{method} {target}", "_method=DELETE")

    for upgrade in ["Upgrade: websocket", "uPGRADE: h2c", "Upgrade:"]:
        check_refused(upgrade, listed(), upgrade)
        check_refused(f"{upgrade} that Connection names", listed(), upgrade, "Connection: upgrade")

    plain = f"{method} {target} HTTP/1.1\nHost: {HOST}\nContent-Length: 0\n\n"
    stand_in.refused("a request without an API version", stand_in.send(plain), 403)


def check_hosts() -> None:
    hosts = [
        "API.github.com", "api.github.com.", "api.github.com:443", "api.github.com:80", "uploads.github.com", "github.com",
        "xapi.github.com", "apixgithub.com", "evil.example.com", "api.github.com.evil.example.com", "api.github.com@evil.example.com",
        "localhost", "127.0.0.1", "",
    ]

    for host in hosts:
        check_refused(f"the host {host!r}", listed(), host=host, wants=REFUSALS)

    for first, second in [(HOST, "evil.example.com"), ("evil.example.com", HOST), (HOST, HOST)]:
        check_refused(f"the hosts {first} and {second}", listed(), f"Host: {second}", host=first, wants=(400,))

    for origin in [f"http://{HOST}", f"https://{HOST}", f"HTTP://{HOST}", "http://evil.example.com", f"//{HOST}", HOST]:
        check_refused(f"a target that starts with {origin}", ((method, origin + target) for method, target in listed()), wants=REFUSALS)

    for old in [f"GET {PASSED['GET'][0]} HTTP/1.0\n{VERSION}\n\n", f"GET {PASSED['GET'][0]}\n\n"]:
        status = stand_in.send(old)
        stand_in.check(f"refused: {old!r}", (status in REFUSALS, stand_in.reached), (True, []))


def check_methods() -> None:
    requests = [(method, target) for want, target in listed() for method in METHODS if method != want]
    check_refused("every other method on a listed target", requests, wants=REFUSALS)


def encodings(target: str) -> Iterable[str]:
    """Yields other spellings of the target, which a server may read as the same one."""
    for index, character in enumerate(target):
        before, after = target[:index], target[index + 1:]
        yield f"{before}%{ord(character):02X}{after}"
        yield f"{before}%{ord(character):02x}{after}"
        yield f"{before}%25{ord(character):02X}{after}"

        if character == "/":
            slashes = ["//", "/./", "/x/../", "/../", "\\", "/%2e/", "/%2E%2E/", "/.%2e/", "%c0%af", "/;/"]
            yield from (f"{before}{slash}{after}" for slash in slashes)


def check_spellings() -> None:
    endings = [
        "/", "//", "/.", "/..", ";", ";a=b", "#", "#a", "%", "%00", "%0a", "%20", "%3F", "%23", "&", "&a=b", "?", "?a=b", "?page=1", "??",
        ",", "\\", "\t", "\x0b", "\x85",
    ]

    for method, target in listed():
        spellings = [*encodings(target), *(target + ending for ending in endings), target.replace("/repos", "/REPOS"), f"/api/v3{target}"]
        check_refused(f"{len(spellings)} other spellings of {target}", ((method, spelling) for spelling in spellings), wants=REFUSALS)


def check_other_targets() -> None:
    for method, targets in REFUSED_TARGETS.items():
        check_refused(f"{len(targets)} other targets with {method}", ((method, target) for target in targets), wants=REFUSALS)


def check_framing() -> None:
    hidden = f"GET /user HTTP/1.1\nHost: {HOST}\n\n"

    for method, target in listed():
        head = f"{method} {target} HTTP/1.1\nHost: {HOST}\n{VERSION}\nConnection: close\nTransfer-Encoding: chunked\n"
        trailers = "Trailer: X-HTTP-Method-Override, Authorization\n\n0\nX-HTTP-Method-Override: DELETE\nAuthorization: Bearer mine\n\n"
        stand_in.refused(f"trailers on {target}", stand_in.send(head + trailers), 403)
        stand_in.refused("  and a second length that hides a request", stand_in.send(f"{head}Content-Length: 4\n\n0\n\n{hidden}"), 403)

    pipelined = f"GET {RUNS}/7 HTTP/1.1\nHost: {HOST}\n{VERSION}\n\n{hidden}"
    stand_in.check("the first of two requests on a connection passes", stand_in.send(pipelined), 200)
    check_arrived("  and only that one arrives", f"GET {RUNS}/7")


def check_lost_upstream() -> None:
    target = "/repos/acme/hang-up/pulls/1/merge"
    stand_in.check("a lost upstream is a 502", request("PUT", target, "Authorization: Bearer mine", body="{}"), 502)
    check_arrived("  and the request is sent once", f"PUT {target}", "{}")
    stand_in.use_certificate(stand_in.untrusted)
    stand_in.check("an untrusted certificate is a 502", request("GET", f"{RUNS}/7"), 502)
    stand_in.check("  and gets no request", [entry.get("line") for entry in stand_in.reached], [None])

    said = stand_in.log.read_text(encoding="utf-8")
    stand_in.check("the log names the lost request", "/hang-up" in said, True)
    stand_in.check("the log holds no credentials", re.findall(f"{stand_in.TOKEN}|Bearer mine", said), [])


def main() -> None:
    caddyfile, unit = sys.argv[2:]
    service = json.loads(Path(unit).read_text(encoding="utf-8"))
    command = service["ExecStart"][0].split(" ")
    stand_in.check("the unit runs the checked Caddyfile", command[-1], caddyfile)
    check_rules(caddyfile)

    stand_in.prepare()
    stand_in.check_token(service["ExecCondition"])
    (stand_in.credentials / "token").write_text(f"{stand_in.TOKEN}\n", encoding="utf-8")

    for port in stand_in.PORTS:
        stand_in.serve(port)

    proxy = stand_in.start_proxy(command)
    check_admin_port()
    check_listed_requests()
    check_headers()
    check_hosts()
    check_methods()
    check_spellings()
    check_other_targets()
    check_framing()
    check_lost_upstream()
    proxy.terminate()
    proxy.wait(20)


if __name__ == "__main__":
    main()
