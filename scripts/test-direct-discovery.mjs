// Run from native/ after cargo build --locked -p invid-core --example probe.
import assert from "node:assert/strict";
import { spawn, execFileSync } from "node:child_process";
import { X509Certificate } from "node:crypto";
import { once } from "node:events";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { createServer } from "node:https";
import { tmpdir } from "node:os";
import { join } from "node:path";

const root = mkdtempSync(join(tmpdir(), "invid-probe-"));
try {
  execFileSync("openssl", ["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
    "-subj", "/CN=localhost", "-keyout", "key", "-out", "cert"], { cwd: root, stdio: "ignore" });
  const cert = readFileSync(join(root, "cert"));
  const key = readFileSync(join(root, "key"));
  const pin = new X509Certificate(cert).fingerprint256;
  const host = "127.0.0.1";
  const serverId = "test-id";
  const info = { protocol: 2, serverId, online: 3, maxUsers: 64, passwordRequired: false,
    name: "Test", version: "1.0.0", features: ["categories"] };
  for (const ecdhCurve of ["X25519MLKEM768", "X25519"]) {
    let body = JSON.stringify(info);
    let status = 200;
    let requests = 0;
    const server = createServer({ key, cert, ecdhCurve }, (req, res) => {
      requests++;
      assert.equal(req.url, "/api/info");
      assert.equal(req.method, "GET");
      assert.equal(req.headers.authorization, undefined);
      assert.equal(req.headers.cookie, undefined);
      if (status === 0) return;
      res.writeHead(status, { Location: "/must-not-follow" });
      res.end(body);
    });
    server.listen(0, host);
    await once(server, "listening");
    const port = server.address().port;
    async function check(expected, extra = {}, others = []) {
      const child = spawn(process.platform === "win32" ? "target/debug/examples/probe.exe" : "target/debug/examples/probe", [], { timeout: 15000 });
      let output = "";
      child.stdout.on("data", data => { output += data; });
      child.stdin.end(JSON.stringify([{ host, port, name: "Test", serverId, pin, ...extra }, ...others]));
      assert.equal((await once(child, "close"))[0], 0);
      assert.equal(output.trim(), expected);
    }
    try {
      if (ecdhCurve === "X25519") {
        await check("Transport");
        assert.equal(requests, 0);
        continue;
      }
      await check("Identity(ChangedCertificate)", { pin: "11".repeat(32) });
      await check("Untrusted", { pin: undefined });
      assert.equal(requests, 0);
      await check("3 64 false");
      await check("Identity(ChangedServer)", { serverId: "other" });
      await check("Identity(ClaimedElsewhere)", { serverId: undefined },
        [{ host: "other.invalid", port, name: "Other", serverId }]);
      status = 302;
      await check("InvalidResponse");
      status = 200;
      body = JSON.stringify({ ...info, protocol: 1 });
      await check("Protocol");
      body = JSON.stringify(info) + " ".repeat(65536);
      await check("InvalidResponse");
      body = "{";
      await check("InvalidResponse");
      status = 0;
      await check("Timeout");
    } finally {
      server.close();
      server.closeAllConnections();
    }
  }
  console.log("Direct discovery policies passed");
} finally {
  rmSync(root, { recursive: true, force: true });
}
