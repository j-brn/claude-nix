"""Checks that the server of claude.githubMcp, started as its unit does with a dummy token, serves exactly the expected tools.

usage: github-mcp-server.test.py GH_PROXY_TEST UNIT_JSON TOOLS
Run with TMPDIR set: the dummy token file goes there.
"""

import importlib.util
import json
import os
import socket
import subprocess
import sys
from pathlib import Path

spec = importlib.util.spec_from_file_location("gh_proxy", sys.argv[1])
stand_in = importlib.util.module_from_spec(spec)
spec.loader.exec_module(stand_in)

TOKEN = "github_pat_check_0"
# None of these may get through to the server: they would add tools and send the token to another host.
ENVIRONMENT = {
    "GITHUB_TOOLSETS": "all", "GITHUB_TOOLS": "merge_pull_request", "GITHUB_READ_ONLY": "false", "GITHUB_INSIDERS": "true",
    "GITHUB_FEATURES": "remote_mcp_ui_apps", "GITHUB_HOST": "https://evil.example.com",
}
WRITES = ["merge_pull_request", "actions_run_trigger", "issue_write"]


def ask(command: list[str], *calls: tuple[str, dict]) -> tuple[list[dict], str]:
    """Starts the command on a socket and returns its answers to the calls and its log."""
    hello = {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "check", "version": "0"}}
    requests = [{"jsonrpc": "2.0", "id": number, "method": method, "params": params}
                for number, (method, params) in enumerate([("initialize", hello), *calls])]
    requests.insert(1, {"jsonrpc": "2.0", "method": "notifications/initialized"})
    ours, theirs = socket.socketpair()

    with ours, theirs, ours.makefile("rw", encoding="utf-8") as connection:
        ours.settimeout(30)
        server = subprocess.Popen(command, stdin=theirs, stdout=theirs, stderr=subprocess.PIPE, encoding="utf-8", env=ENVIRONMENT)
        theirs.close()
        connection.writelines(json.dumps(request) + "\n" for request in requests)
        connection.flush()
        answers = [json.loads(connection.readline()) for _ in range(len(calls) + 1)]
        ours.shutdown(socket.SHUT_WR)
        _, log = server.communicate(timeout=30)

    stand_in.check("  the server ends with its connection", server.returncode, 0)
    answers.sort(key=lambda answer: answer["id"])

    return answers[1:], log


def main() -> None:
    unit, tools = (Path(path).read_text(encoding="utf-8") for path in sys.argv[2:])
    credentials = Path(os.environ["TMPDIR"])
    (credentials / "token").write_text(f"{TOKEN}\n", encoding="utf-8")
    command = json.loads(unit)["ExecStart"][0].replace("%d", str(credentials)).split(" ")
    call = {"name": WRITES[0], "arguments": {"owner": "o", "repo": "r", "pullNumber": 1}}

    with_writes = [*command[:-1], ",".join([command[-1], *WRITES])]

    # Without --read-only the second command would serve the tools that write.
    for what, line in {"the unit": command, "the unit with writes among its tools": with_writes}.items():
        (listed, called), log = ask(line, ("tools/list", {}), ("tools/call", call))
        names = sorted(tool["name"] for tool in listed["result"]["tools"])
        stand_in.check(f"{what} serves exactly the listed tools", names, sorted(tools.split()))
        stand_in.check("  and no call of another one", called.get("error", {}).get("message"), f'unknown tool "{WRITES[0]}"')
        stand_in.check("  its log names neither the token nor another host", [word for word in (TOKEN, "evil") if word in log], [])


if __name__ == "__main__":
    main()
