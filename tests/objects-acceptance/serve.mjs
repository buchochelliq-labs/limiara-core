// Serves the production web build (apps/web/dist) same-origin with the real API at `apiBase`, for the browser journeys.
import {createServer, request as httpRequest} from 'node:http';
import {readFile, stat} from 'node:fs/promises';
import {extname, join, normalize} from 'node:path';
import {fileURLToPath} from 'node:url';

const dist = fileURLToPath(new URL('../../apps/web/dist/', import.meta.url));
const types = {'.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css', '.svg': 'image/svg+xml', '.woff2': 'font/woff2', '.png': 'image/png'};

/** The address it is served at, and how to end it. */
export async function serveShell(apiBase) {
  const server = createServer(async (incoming, outgoing) => {
    const url = new URL(incoming.url ?? '/', 'http://shell.local');
    if (url.pathname.startsWith('/api/') || url.pathname.startsWith('/auth/') || url.pathname.startsWith('/health/')) {
      const upstream = httpRequest({
        host: apiBase.hostname,
        port: apiBase.port,
        method: incoming.method,
        path: url.pathname + url.search,
        headers: {...incoming.headers, host: apiBase.host},
      }, response => {
        outgoing.writeHead(response.statusCode ?? 502, response.headers);
        response.pipe(outgoing);
      });
      upstream.on('error', () => { outgoing.writeHead(502); outgoing.end(); });
      incoming.pipe(upstream);
      return;
    }
    let file = normalize(join(dist, decodeURIComponent(url.pathname)));
    if (!file.startsWith(dist)) { outgoing.writeHead(400); outgoing.end(); return; }
    try {
      if (!(await stat(file)).isFile()) throw new Error('not a file');
    } catch {
      file = join(dist, 'index.html');
    }
    outgoing.writeHead(200, {'content-type': types[extname(file)] ?? 'application/octet-stream'});
    outgoing.end(await readFile(file));
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  return {origin: `http://127.0.0.1:${server.address().port}`, close: () => server.close()};
}
