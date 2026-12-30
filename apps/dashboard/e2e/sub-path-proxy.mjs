// A host Rustrak shares: `/rustrak` goes to it with the prefix removed, and
// anything else belongs to another application. A page, script or API call
// that loses the prefix therefore fails here, as it would behind a real proxy;
// the server itself also answers without it, which would hide the mistake.
import http from 'node:http';

const [port, upstream] = process.argv.slice(2).map(Number);
const BASE = '/rustrak';

http
  .createServer((req, res) => {
    if (req.url !== BASE && !req.url.startsWith(`${BASE}/`)) {
      res.writeHead(404).end('another application');
      return;
    }
    const proxied = http.request(
      {
        host: '127.0.0.1',
        port: upstream,
        method: req.method,
        path: req.url.slice(BASE.length) || '/',
        headers: req.headers,
      },
      (answer) => {
        res.writeHead(answer.statusCode, answer.headers);
        answer.pipe(res);
      },
    );
    proxied.on('error', () => res.writeHead(502).end());
    req.pipe(proxied);
  })
  .listen(port, '127.0.0.1');
