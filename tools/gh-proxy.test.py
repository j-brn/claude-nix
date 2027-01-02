"""Runs the proxy of claude.gh against a stand-in for GitHub that every host name leads to.

usage: gh-proxy.test.py CADDYFILE UNIT_JSON GH
Needs root in a network namespace of its own, and an empty /etc and home directory.
"""

import json
import re
import signal
import socket
import ssl
import stat
import subprocess
import sys
import threading
import time
from pathlib import Path

TOKEN = "github_pat_check_0123456789"
API = ["api.github.com", "uploads.github.com"]
STORAGE = [
    "codeload.github.com",
    "release-assets.githubusercontent.com",
    "results-receiver.actions.githubusercontent.com",
    "productionresultssa0.blob.core.windows.net",
]
REFUSED = [
    "github.com",
    "evil.example.com",
    "127.0.0.1",
    "localhost",
    "evilapi.github.com",
    "evilcodeload.github.com",
    "x.codeload.github.com",
    "githubusercontent.com",
    "evilgithubusercontent.com",
    "x.evilgithubusercontent.com",
    "x.githubusercontent.com.evil.example.com",
    "blob.core.windows.net",
    "x.evilblob.core.windows.net",
    "x.blob.core.windows.net.evil.example.com",
    "xgithubusercontentxcom",
]
# These would lead to a permitted host if the header were not compared as sent.
REFUSED_AS_SENT = [
    "API.github.com",
    "api.github.com.",
    "api.github.com:443",
    "api.github.com:8443",
    "x.githubusercontent.com:8443",
    "evil.example.com:443",
    "127.0.0.1:443",
]
# Every other method, in any case, is refused on the API hosts.
API_METHODS = ["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE"]
REFUSED_METHODS = ["TRACE", "trace", "TRACK", "OPTIONS", "PROPFIND", "get", "CONNECT"]
# The environment of the proxy names it, and nothing may arrive there.
HTTPS_PROXY_PORT = 3128
PORTS = [80, 443, 8443, HTTPS_PROXY_PORT]

NAMES = [*API, *STORAGE, *(host for host in REFUSED if host != "127.0.0.1"), "x.githubusercontent.com"]

state = Path.home() / ".local/state/claude-gh"
sock = state / "sock"
credentials = Path("/tmp/credentials")
log = Path("/tmp/caddy.log")
trusted, untrusted = Path("/etc/ssl/certs/ca-certificates.crt"), Path("/tmp/untrusted.crt")
context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
server_names: list[str | None] = []
context.sni_callback = lambda _connection, name, _context: server_names.append(name)
reached: list[dict] = []


def check(what: str, got: object, want: object) -> None:
    if got != want:
        sys.exit(f"FAILED {what}\n  expected: {want}\n  got:      {got}")
    print(f"ok     {what}")


def use_certificate(certificate: Path) -> None:
    """Has the stand-in answer for every name with a new certificate, written to the path."""
    key = Path("/tmp/key.pem")
    subprocess.run(
        ["openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes", "-days", "2",
         "-subj", "/CN=stand-in", "-addext", "subjectAltName=IP:127.0.0.1," + ",".join(f"DNS:{name}" for name in NAMES),
         "-keyout", key, "-out", certificate],
        check=True, capture_output=True, timeout=30,
    )
    context.load_cert_chain(certificate, key)


def prepare() -> None:
    Path("/etc/hosts").write_text("".join(f"127.0.0.1 {name}\n" for name in NAMES), encoding="utf-8")
    trusted.parent.mkdir(parents=True)
    use_certificate(trusted)
    state.mkdir(parents=True)
    credentials.mkdir()


def serve(port: int) -> None:
    """Records each connection to the port, with the server name and the request when it speaks TLS."""
    listener = socket.create_server(("127.0.0.1", port))

    def answer() -> None:
        while True:
            raw, _ = listener.accept()
            entry: dict = {"port": port}
            reached.append(entry)
            raw.settimeout(5)
            try:
                with context.wrap_socket(raw, server_side=True) as connection:
                    head = b""
                    while b"\r\n\r\n" not in head and (part := connection.recv(65536)):
                        head += part
                    head, _, body = head.partition(b"\r\n\r\n")
                    line, *headers = head.decode().split("\r\n")
                    headers = [tuple(header.split(": ", 1)) for header in headers]

                    while len(body) < int(dict(headers).get("Content-Length", 0)) and (part := connection.recv(65536)):
                        body += part

                    entry.update(server_name=server_names[-1], line=line, headers=headers, body=body.decode())
                    if "hang-up" in line:
                        continue
                    moved = "Location: https://release-assets.githubusercontent.com/log?sig=1\r\n" if "moved" in line else ""
                    status = "302 Found" if moved else "200 OK"
                    body = "" if line.startswith("HEAD ") else '{"from":"up"}'
                    connection.sendall(
                        f"HTTP/1.1 {status}\r\n{moved}Content-Type: application/json\r\nContent-Length: 13\r\nConnection: close\r\n\r\n"
                        f"{body}".encode()
                    )
            except OSError as error:
                entry["error"] = str(error)

    threading.Thread(target=answer, daemon=True).start()


def send(request: str) -> int:
    """Sends the request as written and returns the status of the answer."""
    with socket.socket(socket.AF_UNIX) as connection:
        connection.settimeout(10)
        connection.connect(str(sock))
        connection.sendall(request.replace("\n", "\r\n").encode())
        return int(connection.recv(65536).split(b" ", 2)[1])


def request(method: str, host: str, *headers: str, target: str = "/a/../b//c?d=%2F") -> int:
    return send("\n".join([f"{method} {target} HTTP/1.1", f"Host: {host}", *headers, "Connection: close", "", ""]))


def forwarded(host: str, status: int) -> dict[str, list[str]]:
    """Checks that the one request that arrived went to the host, and returns its headers by lower-case name."""
    check(f"  answer from {host}", (status, len(reached)), (200, 1))
    entry = reached.pop()
    headers: dict[str, list[str]] = {}
    for name, value in entry["headers"]:
        headers.setdefault(name.lower(), []).append(value)
    check(f"  {host} over TLS on 443", (entry["port"], entry["server_name"], headers["host"]), (443, host, [host]))
    return headers


def refused(what: str, status: int, want: int = 404) -> None:
    check(f"{what} is refused and reaches nothing", (status, reached), (want, []))


def check_token(program: str) -> None:
    accepted = {
        TOKEN: True, f"{TOKEN}\n": True, "": False, "\n": False, "ghp_0123456789": False, "gho_0123456789": False,
        f"ghp_0123456789\n{TOKEN}": False, f"{TOKEN}\nghp_0123456789": False, f" {TOKEN}": False, "github_pat_": False,
    }
    for token, want in accepted.items():
        (credentials / "token").write_text(token, encoding="utf-8")
        done = subprocess.run(
            [program], env={"CREDENTIALS_DIRECTORY": str(credentials)}, capture_output=True, encoding="utf-8", timeout=30,
        )
        # systemd skips the unit for 1 to 254 only.
        check(f"the unit starts with the token file {token!r}: {want}", done.returncode, 0 if want else 1)
        check("  its message holds no token", bool(re.search("(_pat|ghp|gho)_0?[a-z0-9]", done.stderr)), False)


def start_proxy(command: list[str]) -> subprocess.Popen[bytes]:
    """Starts the proxy as the unit does, next to the socket of an earlier instance that was killed."""
    with socket.socket(socket.AF_UNIX) as stale:
        stale.bind(str(sock))

    https_proxy = f"http://127.0.0.1:{HTTPS_PROXY_PORT}"
    environment = {
        "CREDENTIALS_DIRECTORY": str(credentials), "STATE_DIRECTORY": str(state), "XDG_DATA_HOME": "/tmp",
        "HTTPS_PROXY": https_proxy, "https_proxy": https_proxy,
    }

    with log.open("wb") as output:
        proxy = subprocess.Popen(command, stdout=output, stderr=subprocess.STDOUT, env=environment, umask=0o077)

    deadline = time.monotonic() + 20

    while "serving initial configuration" not in log.read_text(encoding="utf-8"):
        if proxy.poll() is not None or time.monotonic() > deadline:
            sys.exit(f"the proxy did not start:\n{log.read_text(encoding='utf-8')}")

        time.sleep(0.1)

    check("the socket is only for its owner", oct(stat.S_IMODE(sock.stat().st_mode)), "0o600")

    return proxy


def check_api_hosts() -> None:
    sent = {
        "no credentials": [],
        "its own token": ["Authorization: token mine"],
        "odd case and two headers": ["aUTHORIZATION: Bearer mine", "AUTHORIZATION: Bearer other"],
        "a header that Connection names": ["Authorization: Bearer mine", "Connection: Authorization"],
    }

    for host in API:
        for method in API_METHODS:
            for what, headers in sent.items():
                print(f"{method} {host} with {what}")
                got = forwarded(host, request(method, host, *headers, "Content-Length: 0"))
                check("  the token is the only authorization", got["authorization"], [f"Bearer {TOKEN}"])

        request("GET", host)
        check("the path arrives as sent", reached.pop()["line"], "GET /a/../b//c?d=%2F HTTP/1.1")

        for method in REFUSED_METHODS:
            refused(f"{method} {host}", request(method, host, "Content-Length: 0"))

    got = forwarded("api.github.com", request("GET", "evil.example.com", target="http://api.github.com/x"))
    check("  the token is the only authorization", got["authorization"], [f"Bearer {TOKEN}"])
    check("a redirect is passed on", request("GET", "api.github.com", target="/moved"), 302)
    check("  and not followed", [entry["line"] for entry in reached], ["GET /moved HTTP/1.1"])
    reached.clear()


def check_storage_hosts() -> None:
    credential_names = ("authorization", "cookie", "proxy-authorization")

    for host in STORAGE:
        got = forwarded(host, request("GET", host, "Authorization: token mine", "aUTHORIZATION: x", "cookie: a=b", "Cookie: c=d"))
        check("  no credentials arrive", [name for name in got if name in credential_names], [])

        for method in ["POST", "PUT", "DELETE", "HEAD", "get"]:
            refused(f"{method} {host}", request(method, host, "Content-Length: 0"))


def check_refusals() -> None:
    for host in [*REFUSED, *REFUSED_AS_SENT]:
        for method in ["GET", "POST"]:
            refused(f"{method} {host}", request(method, host, "Content-Length: 0"))

    for host in [*API, STORAGE[1]]:
        refused(f"an upgrade on {host}", request("GET", host, "Upgrade: websocket"))
        refused(f"an upgrade in odd case on {host}", request("GET", host, "uPGRADE: h2c"))

        for authority in [host, f"{host}:443"]:
            refused(f"a CONNECT to {authority}", send(f"CONNECT {authority} HTTP/1.1\nHost: {authority}\n\n"))

    for hosts in [("api.github.com", "evil.example.com"), ("evil.example.com", "api.github.com")]:
        refused(f"a request with the hosts {hosts}", request("GET", hosts[0], f"Host: {hosts[1]}"), 400)

    # The host of an absolute request line counts, for the choice of the upstream as for the header it gets.
    refused("an absolute request line to another host", request("GET", "api.github.com", target="http://evil.example.com/"))


def run_gh(gh: str, *args: str) -> tuple[int, str]:
    done = subprocess.run(
        [gh, *args], capture_output=True, encoding="utf-8", timeout=30, cwd="/tmp", env={"HOME": str(Path.home()), "PATH": ""},
    )

    return done.returncode, done.stdout + done.stderr


def check_gh(gh: str) -> None:
    check("gh reads through the socket", run_gh(gh, "api", "repos/o/r"), (0, '{"from":"up"}'))
    check("  with the token", forwarded("api.github.com", 200)["authorization"], [f"Bearer {TOKEN}"])
    check("gh follows a redirect to a storage host", run_gh(gh, "api", "moved"), (0, '{"from":"up"}'))
    check("  through the socket", [entry["server_name"] for entry in reached], ["api.github.com", "release-assets.githubusercontent.com"])
    check("  without credentials", "authorization" in dict(reached[1]["headers"]), False)
    reached.clear()
    status, said = run_gh(gh, "api", "https://evil.example.com/x")
    check("gh gets a 404 for another host", (status, "HTTP 404" in said, reached), (1, True, []))


def check_lost_upstreams() -> None:
    lost = request("POST", "api.github.com", "Authorization: Bearer mine", "Content-Length: 0", target="/hang-up")
    check("a lost upstream is a 502", lost, 502)
    reached.clear()
    use_certificate(untrusted)

    for host in [API[0], STORAGE[1]]:
        check(f"{host} with an untrusted certificate is a 502", request("GET", host), 502)
        check("  and gets no request", [entry.get("line") for entry in reached], [None])
        reached.clear()

    said = log.read_text(encoding="utf-8")
    check("the log names the lost request", "/hang-up" in said, True)
    check("the log holds no credentials", [word for word in (TOKEN, "Bearer mine", "token mine") if word in said], [])


def check_stopped_proxy(proxy: subprocess.Popen[bytes], gh: str) -> None:
    proxy.send_signal(signal.SIGTERM)
    proxy.wait(20)
    reached.clear()
    status, said = run_gh(gh, "api", "repos/o/r")
    check("without the proxy gh fails and goes nowhere else", (status, "claude-gh/sock" in said, reached), (1, True, []))


def main() -> None:
    caddyfile, unit, gh = sys.argv[1:]
    service = json.loads(Path(unit).read_text(encoding="utf-8"))
    command = service["ExecStart"][0].split(" ")
    check("the unit runs the checked Caddyfile", command[-1], caddyfile)

    prepare()
    check_token(service["ExecCondition"])
    (credentials / "token").write_text(f"{TOKEN}\n", encoding="utf-8")

    for port in PORTS:
        serve(port)

    proxy = start_proxy(command)
    check_api_hosts()
    check_storage_hosts()
    check_refusals()
    check_gh(gh)
    check_lost_upstreams()
    check_stopped_proxy(proxy, gh)


if __name__ == "__main__":
    main()
