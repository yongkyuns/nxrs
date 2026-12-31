"""Verify that the generated Zed settings support cross-workspace navigation."""

import asyncio
import json
import os
from pathlib import Path


async def send(server, method, params=None, request_id=None):
    message = {"jsonrpc": "2.0", "method": method, "params": params}
    if request_id is not None:
        message["id"] = request_id
    await write_message(server, message)


async def write_message(server, message):
    body = json.dumps(message).encode()
    server.stdin.write(f"Content-Length: {len(body)}\r\n\r\n".encode() + body)
    await server.stdin.drain()


async def request(server, request_id, method, params=None):
    await send(server, method, params, request_id)
    while True:
        header = await server.stdout.readuntil(b"\r\n\r\n")
        length = next(
            int(line.split(b":", 1)[1])
            for line in header.splitlines()
            if line.lower().startswith(b"content-length:")
        )
        message = json.loads(await server.stdout.readexactly(length))
        if "method" in message and "id" in message:
            # No client-side requests are advertised by this test client.
            await write_message(server, {
                "jsonrpc": "2.0", "id": message["id"],
                "error": {"code": -32601, "message": "Method not supported"},
            })
        elif message.get("id") == request_id:
            return message


async def navigate(server, root, config):
    source = root / "website/examples/blinky/src/main.rs"
    definition = root / "hal/timer/src/lib.rs"
    text = source.read_text()
    line, column = next(
        (number, content.index("timer::periodic") + len("timer::"))
        for number, content in enumerate(text.splitlines())
        if "timer::periodic(" in content
    )
    expected_line = next(
        number for number, content in enumerate(definition.read_text().splitlines())
        if content.startswith("pub fn periodic<")
    )
    initialized = await request(server, 1, "initialize", {
        "processId": os.getpid(), "rootUri": root.as_uri(), "capabilities": {},
        "workspaceFolders": [{"uri": root.as_uri(), "name": "nxrs"}],
        "initializationOptions": config["initialization_options"],
    })
    if "error" in initialized:
        raise RuntimeError(f"rust-analyzer initialization failed: {initialized}")
    await send(server, "initialized", {})
    await send(server, "textDocument/didOpen", {"textDocument": {
        "uri": source.as_uri(), "languageId": "rust", "version": 1, "text": text,
    }})
    request_id = 2
    while True:
        response = await request(server, request_id, "textDocument/definition", {
            "textDocument": {"uri": source.as_uri()},
            "position": {"line": line, "character": column},
        })
        locations = response.get("result") or []
        if isinstance(locations, dict):
            locations = [locations]
        if any(
            location["uri"] == definition.as_uri()
            and location["range"]["start"]["line"] == expected_line
            for location in locations
        ):
            break
        request_id += 1
        await asyncio.sleep(1)
    await request(server, request_id + 1, "shutdown")
    await send(server, "exit")
    if await server.wait() != 0:
        raise RuntimeError(f"rust-analyzer exited with status {server.returncode}")
    print("PASS: rust-analyzer resolves Blinky's timer::periodic to the timer HAL")


async def check():
    root = Path(__file__).resolve().parents[2]
    config = json.loads((root / ".zed/settings.json").read_text())["lsp"]["rust-analyzer"]
    expected = {"Cargo.toml"} | {
        path.relative_to(root).as_posix()
        for path in root.glob("website/examples/*/Cargo.toml")
    }
    linked = set(config["initialization_options"].get("linkedProjects", []))
    if linked != expected:
        raise RuntimeError(f"Editor workspace mismatch: missing {expected - linked}, extra {linked - expected}")
    server = await asyncio.create_subprocess_exec(
        "rust-analyzer", cwd=root, env=os.environ | config["binary"].get("env", {}),
        stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE,
    )
    try:
        await asyncio.wait_for(navigate(server, root, config), timeout=180)
    except asyncio.TimeoutError as error:
        raise RuntimeError("rust-analyzer did not resolve the timer definition within 180 seconds") from error
    finally:
        if server.returncode is None:
            server.kill()
            await server.wait()


if __name__ == "__main__":
    asyncio.run(check())
