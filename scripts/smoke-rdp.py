#!/usr/bin/env python3
"""Exercise a real FreeRDP desktop through the pinned Simba QUIC gateway on Linux."""
import argparse
import asyncio
from contextlib import asynccontextmanager, suppress
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
TEST = "viewer::tests::native_frame_through_pinned_gateway"


def build_binary(package, *, test, env):
    command = ["cargo", "test", "--no-run"] if test else ["cargo", "build"]
    result = subprocess.run(
        [*command, "--locked", "-p", package, "--message-format=json-render-diagnostics"],
        cwd=ROOT, env=env, check=True, stdout=subprocess.PIPE, text=True,
    )
    for line in result.stdout.splitlines():
        event = json.loads(line)
        if (event.get("reason") == "compiler-artifact" and event["target"]["name"] == package
                and event["profile"]["test"] == test and event.get("executable")):
            return event["executable"]
    raise RuntimeError(f"Cargo did not return the {package} executable")


def fixture_bmp(path):
    # 32x32 uncompressed 24-bit BMP, orange in BGR byte order, 4-byte-aligned rows.
    width = height = 32
    pixels = bytes((0, 165, 255)) * (width * height)
    header = struct.pack("<2sIHHI", b"BM", 54 + len(pixels), 0, 0, 54)
    bitmap = struct.pack("<IiiHHIIiiII", 40, width, height, 1, 24, 0, len(pixels), 0, 0, 0, 0)
    path.write_bytes(header + bitmap + pixels)


@asynccontextmanager
async def child(argv, *, env, cwd, stdout, stderr):
    proc = await asyncio.create_subprocess_exec(*argv, env=env, cwd=cwd, stdout=stdout, stderr=stderr)
    try:
        yield proc
    finally:
        if proc.returncode is None:
            with suppress(ProcessLookupError):
                proc.terminate()
            try:
                await asyncio.wait_for(proc.wait(), 3)
            except asyncio.TimeoutError:
                with suppress(ProcessLookupError):
                    proc.kill()
                await proc.wait()


async def pump(reader, writer):
    try:
        while data := await reader.read(65536):
            writer.write(data)
            await writer.drain()
    finally:
        if writer.can_write_eof():
            with suppress(ConnectionError, OSError):
                writer.write_eof()


async def relay(client, downstream, unix_socket):
    upstream = None
    try:
        source, upstream = await asyncio.open_unix_connection(str(unix_socket))
        await asyncio.gather(pump(client, upstream), pump(source, downstream))
    except ConnectionError:
        # A desktop client may end a session immediately after validating the first frame.
        pass
    finally:
        for writer in (upstream, downstream):
            if writer:
                writer.close()
                with suppress(ConnectionError):
                    await writer.wait_closed()


async def wait_for_socket(path, proc):
    for _ in range(100):
        if path.is_socket():
            return
        if proc.returncode is not None:
            raise RuntimeError(f"FreeRDP sample exited with {proc.returncode} before listening")
        await asyncio.sleep(0.05)
    raise RuntimeError("FreeRDP sample did not open its private Unix socket")


async def run_test(work, env, sample, server_bin, test_bin):
    # FreeRDP's --local-only socket lives in its temporary directory. The relay
    # exposes it only to the Simba gateway on an OS-assigned loopback TCP port.
    unix_socket = None

    async def accept(reader, writer):
        await relay(reader, writer, unix_socket)

    bridge = await asyncio.start_server(accept, "127.0.0.1", 0)
    port = bridge.sockets[0].getsockname()[1]
    unix_socket = work / f"tfreerdp-server.{port}"
    backend = f"127.0.0.1:{port}"
    sample_args = [sample, "--local-only", f"--port={port}", "--cert=server.crt", "--key=server.key"]
    server_args = [server_bin, "--state-dir", str(work / "robot"), "serve", "--listen", "127.0.0.1:0",
                   "--backend", backend, "--no-discovery"]
    with (work / "services.log").open("w+") as log:
        try:
            async with bridge, child(sample_args, env=env, cwd=work, stdout=log, stderr=log) as sample_proc:
                await wait_for_socket(unix_socket, sample_proc)
                async with child(server_args, env=env, cwd=work, stdout=asyncio.subprocess.PIPE, stderr=log) as server:
                    route = (await asyncio.wait_for(server.stdout.readline(), 5)).decode().split()
                    pin = (await asyncio.wait_for(server.stdout.readline(), 5)).decode().split()
                    if len(route) != 4 or route[0] != "Simba" or route[-1] != backend or len(pin) != 2 or pin[0] != "SHA-256":
                        raise RuntimeError(f"unexpected gateway startup output: {route}, {pin}")
                    test_env = dict(env, SIMBA_TEST_GATEWAY=route[1], SIMBA_TEST_GATEWAY_PIN=pin[1])
                    args = [test_bin, TEST, "--exact", "--ignored", "--nocapture"]
                    async with child(args, env=test_env, cwd=work, stdout=asyncio.subprocess.PIPE,
                                     stderr=asyncio.subprocess.STDOUT) as test:
                        output, _ = await asyncio.wait_for(test.communicate(), 35)
                        text = output.decode(errors="replace")
                        if test.returncode or "test result: ok. 1 passed" not in text:
                            raise RuntimeError(text)
                        print(f"PASS  {TEST}\n      Native RGBA frame and keyboard/pointer input through {route[1]}")
        except BaseException:
            log.seek(0)
            sys.stderr.write(log.read()[-6000:])
            raise


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sdk-prefix", type=Path, help="FreeRDP SDK prefix containing bin, include and lib")
    parser.add_argument("--sample-server", help="explicit path to the FreeRDP 3 sample server")
    args = parser.parse_args()
    if not sys.platform.startswith("linux"):
        parser.error("this fixture uses the Linux FreeRDP sample server")
    env = os.environ.copy()
    if args.sdk_prefix:
        prefix = args.sdk_prefix.resolve()
        libdirs = [prefix / "lib", prefix / "lib64", *(p.parent for p in (prefix / "lib").glob("*/pkgconfig"))]
        for name, paths in [("PATH", [prefix / "bin"]), ("LD_LIBRARY_PATH", libdirs),
                            ("PKG_CONFIG_PATH", [p / "pkgconfig" for p in libdirs] + [prefix / "share/pkgconfig"])]:
            env[name] = os.pathsep.join([*(str(p) for p in paths if p.is_dir()), *([env[name]] if env.get(name) else [])])
    names = [args.sample_server] if args.sample_server else ["sfreerdp-server3", "sfreerdp-server"]
    sample = next((exe for name in names if (exe := shutil.which(name, path=env.get("PATH")))), None)
    if not sample:
        parser.error("install the FreeRDP 3 sample server and development packages, or pass --sdk-prefix")
    sample = str(Path(sample).resolve())
    server_bin = build_binary("simba-server", test=False, env=env)
    test_bin = build_binary("simba-client", test=True, env=env)
    with tempfile.TemporaryDirectory(prefix="simba-rdp-") as temp:
        work = Path(temp).resolve()
        env.update(TMPDIR=str(work), TEMP=str(work), TMP=str(work), SIMBA_STATE_DIR=str(work / "client"),
                   SIMBA_PRESENTER_LIBRARY=str(work / "libsimba_rdp_view.so"))
        subprocess.run([ROOT / "scripts/build-presenter.sh", work], env=env, check=True)
        openssl = subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes",
                                  "-keyout", "server.key", "-out", "server.crt", "-subj", "/CN=Simba-smoke",
                                  "-days", "1"], cwd=work, env=env, capture_output=True, text=True)
        if openssl.returncode:
            raise RuntimeError(openssl.stderr)
        fixture_bmp(work / "test_icon.bmp")
        asyncio.run(run_test(work, env, sample, server_bin, test_bin))


if __name__ == "__main__":
    try:
        main()
    except (OSError, RuntimeError, subprocess.CalledProcessError, asyncio.TimeoutError) as error:
        sys.exit(f"RDP smoke test failed: {error}")
