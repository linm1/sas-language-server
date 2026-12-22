#!/usr/bin/env python3
"""Runs a sas-language-server executable through a version check and one language server session.

Usage: python scripts/smoke_test.py <executable> --version <expected>

The exit code is 0 when every check passes. A failed check prints its message and the standard error of the server.
"""

import argparse
import json
import os
import pathlib
import re
import subprocess
import sys
import tempfile
import threading
import time
from urllib.parse import unquote, urlsplit

VERSION_TIMEOUT = 20
# The longest time in seconds of the whole language server session, after which the server is killed.
SESSION_TIMEOUT = 60


class Failure(Exception):
    """A check that did not pass."""


def check(condition, message):
    if not condition:
        raise Failure(message)


def check_version(executable, version):
    result = subprocess.run([executable, "--version"], capture_output=True, timeout=VERSION_TIMEOUT)
    expected = f"sas-language-server {version}\n".encode()
    check(
        result.returncode == 0 and result.stdout == expected,
        f"--version exited with {result.returncode} and wrote {result.stdout!r}, expected {expected!r}\n"
        f"{result.stderr.decode(errors='replace')}",
    )


class Server:
    """A language server process and the messages on its standard streams."""

    def __init__(self, executable):
        pipe = subprocess.PIPE
        self.process = subprocess.Popen([executable, "--stdio"], stdin=pipe, stdout=pipe, stderr=pipe)
        self.errors = []
        self.timed_out = False
        self.drain = threading.Thread(target=lambda: self.errors.extend(self.process.stderr), daemon=True)
        self.drain.start()
        self.watchdog = threading.Timer(SESSION_TIMEOUT, self.expire)
        self.watchdog.start()

    def expire(self):
        self.timed_out = True
        self.process.kill()

    def close(self):
        self.watchdog.cancel()
        self.process.kill()
        self.process.wait()
        self.drain.join(5)

    def send(self, **message):
        body = json.dumps({"jsonrpc": "2.0", **message}).encode()
        self.process.stdin.write(b"Content-Length: %d\r\n\r\n%s" % (len(body), body))
        self.process.stdin.flush()

    def receive(self):
        """Returns the next message, or None at the end of standard output. Every other byte fails."""
        headers = {}
        while (line := self.process.stdout.readline()) != b"\r\n":
            if not line and not headers:
                return None
            header = re.fullmatch(rb"(Content-Length|Content-Type): ([^\r\n]+)\r\n", line)
            check(header, f"standard output holds bytes that are not a message: {line[:200]!r}")
            headers[header[1]] = header[2]
        length = headers.get(b"Content-Length", b"")
        check(length.isdigit(), f"a message has no valid Content-Length: {headers}")
        body = self.process.stdout.read(int(length))
        check(len(body) == int(length), f"a message ends after {len(body)} of {int(length)} bytes")
        message = json.loads(body.decode())
        check(isinstance(message, dict) and message.get("jsonrpc") == "2.0", f"not JSON-RPC 2.0: {body[:200]!r}")
        # A request or notification has a method. A response has an id and either a result or an error.
        is_response = "id" in message and ("result" in message) != ("error" in message)
        check(isinstance(message.get("method"), str) or is_response, f"not an LSP message: {body[:200]!r}")
        return message

    def wait_for(self, matches, what):
        """Answers the requests of the server until a message matches, and returns that message."""
        while True:
            message = self.receive()
            check(message is not None, f"standard output ended before {what}")
            if "method" in message and "id" in message:
                self.send(id=message["id"], result=None)
            if matches(message):
                return message
            check("method" in message, f"a response to no request: {message}")

    def request(self, number, method, **params):
        self.send(id=number, method=method, **params)
        response = self.wait_for(lambda message: "method" not in message, f"the response to {method}")
        check(type(response["id"]) is int and response["id"] == number, f"{method} got the response of another request: {response}")
        check("result" in response, f"{method} failed: {response}")
        return response["result"]


def uri_path(uri):
    """Returns the path of a file URI. A Windows drive is accepted as `C:` and as `c%3A`."""
    parts = urlsplit(uri)
    check(parts.scheme == "file" and not parts.netloc, f"not a local file URI: {uri}")
    path = unquote(parts.path)
    return path[1:] if os.name == "nt" and re.match(r"/[A-Za-z]:", path) else path


def run_session(server, version, workspace):
    macros = workspace / "shared macros.sas"
    macros.write_bytes("/* Grüße 空 */\r\n\r\n%macro greet(who);\r\n  %put &who;\r\n%mend greet;\r\n".encode())
    main = workspace / "main.sas"
    text = "data _null_;\nrun;\n%greet(world)\n"
    main.write_bytes(text.encode())
    root = workspace.as_uri()

    result = server.request(
        1,
        "initialize",
        params={
            "processId": os.getpid(),
            "rootUri": root,
            "workspaceFolders": [{"uri": root, "name": workspace.name}],
            "capabilities": {"window": {"workDoneProgress": True}},
        },
    )
    expected = {"name": "sas-language-server", "version": version}
    check(result.get("serverInfo") == expected, f"serverInfo is {result.get('serverInfo')}, expected {expected}")
    capabilities = result["capabilities"]
    check(capabilities.get("textDocumentSync") == 2, f"textDocumentSync is not incremental: {capabilities}")
    check(capabilities.get("hoverProvider") is True, "hoverProvider is missing")
    check(isinstance(capabilities.get("completionProvider"), dict), "completionProvider is missing")
    check(capabilities.get("definitionProvider") is True, "definitionProvider is missing")
    check(capabilities.get("positionEncoding") == "utf-16", f"positionEncoding is not utf-16: {capabilities}")

    server.send(method="initialized", params={})
    server.wait_for(
        lambda message: message.get("method") == "$/progress" and message["params"]["value"]["kind"] == "end",
        "the end of indexing",
    )
    document = {"uri": main.as_uri(), "languageId": "sas", "version": 1, "text": text}
    server.send(method="textDocument/didOpen", params={"textDocument": document})
    position = {"textDocument": {"uri": main.as_uri()}, "position": {"line": 2, "character": 2}}
    # The server can report the end of indexing before it applies the last indexed files. The watchdog ends the loop.
    while (locations := server.request(2, "textDocument/definition", params=position)) is None:
        time.sleep(0.05)
    check(isinstance(locations, list) and len(locations) == 1, f"expected one definition: {locations}")
    check(os.path.samefile(uri_path(locations[0]["uri"]), macros), f"wrong file: {locations[0]['uri']}")
    check(locations[0]["range"]["start"]["line"] == 2, f"wrong line: {locations[0]['range']}")

    result = server.request(3, "shutdown")
    check(result is None, f"shutdown returned {result}")
    server.send(method="exit")
    # Standard input stays open, so the server has to end because of the exit notification.
    while (message := server.receive()) is not None:
        check("method" in message, f"a response to no request: {message}")
    code = server.process.wait(SESSION_TIMEOUT)
    check(code == 0, f"the server exited with {code}")


def check_session(executable, version):
    with tempfile.TemporaryDirectory(prefix="sas smoke é 空 ") as directory:
        server = Server(executable)
        try:
            run_session(server, version, pathlib.Path(directory))
        except Exception as error:
            server.close()
            reason = f"the session took more than {SESSION_TIMEOUT} s" if server.timed_out else error
            errors = b"".join(server.errors).decode(errors="replace")
            raise Failure(f"{reason}\n--- standard error of the server ---\n{errors}") from error
        finally:
            server.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("executable")
    parser.add_argument("--version", required=True, help="the version that the executable must report")
    arguments = parser.parse_args()
    executable = os.path.abspath(arguments.executable)
    try:
        check_version(executable, arguments.version)
        check_session(executable, arguments.version)
    except (Failure, OSError, subprocess.TimeoutExpired) as error:
        stderr = getattr(error, "stderr", None)
        sys.exit(f"smoke test failed: {error}" + (f"\n{stderr.decode(errors='replace')}" if stderr else ""))
    print(f"smoke test passed: {executable}")


if __name__ == "__main__":
    main()
