"""Loopback-only test TLS termination. Application bytes pass through unchanged."""
import argparse
import asyncio
import pathlib
import ssl


async def pump(src, dst):
    while data := await src.read(64 * 1024):
        dst.write(data)
        await dst.drain()


async def main():
    p = argparse.ArgumentParser()
    p.add_argument("--port", type=int, default=0)
    p.add_argument("--upstream-port", type=int, required=True)
    p.add_argument("--certificate", required=True)
    p.add_argument("--key", required=True)
    p.add_argument("--ready-file", type=pathlib.Path, required=True)
    args = p.parse_args()
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.minimum_version = ssl.TLSVersion.TLSv1_2
    ctx.load_cert_chain(args.certificate, args.key)

    async def tunnel(client_r, client_w):
        upstream_w = None
        try:
            first = await client_r.read(64 * 1024)
            if not first:
                return
            upstream_r, upstream_w = await asyncio.open_connection("127.0.0.1", args.upstream_port)
            upstream_w.write(first)
            await upstream_w.drain()
            upload = asyncio.create_task(pump(client_r, upstream_w))
            download = asyncio.create_task(pump(upstream_r, client_w))
            done, pending = await asyncio.wait((upload, download), return_when=asyncio.FIRST_COMPLETED)
            for task in pending:
                task.cancel()
            await asyncio.gather(*done, *pending, return_exceptions=True)
        except OSError:
            # Deliberately do not log requests, Authorization or payloads.
            pass
        finally:
            for writer in (upstream_w, client_w):
                if writer is not None:
                    writer.close()
                    try:
                        await writer.wait_closed()
                    except (OSError, ssl.SSLError):
                        pass

    server = await asyncio.start_server(tunnel, "127.0.0.1", args.port, ssl=ctx, ssl_handshake_timeout=5)
    ready = args.ready_file.with_suffix(".tmp")
    ready.write_text(str(server.sockets[0].getsockname()[1]), encoding="ascii")
    ready.replace(args.ready_file)
    async with server:
        await server.serve_forever()


if __name__ == "__main__":
    asyncio.run(main())
