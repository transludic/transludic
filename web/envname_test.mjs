// Offline check of envname.ts: `?env.UTSUSHI_X` works as `?env.THESEUS_X` (the project's new
// name beside the old one), and the page passes one spelling, so the last set still wins.
// Run: node web/envname_test.mjs (node 22)
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

if (!process.features.typescript) {
  const { spawnSync } = await import("node:child_process");
  const flags = ["--experimental-transform-types", "--disable-warning=ExperimentalWarning", ...process.execArgv];
  const r = spawnSync(process.execPath, [...flags, ...process.argv.slice(1)], { stdio: "inherit" });
  process.exit(r.status ?? 1);
}

const { envKey, envParams, hasEnvParam } = await import("./envname.ts");
const p = (s) => new URLSearchParams(s);

// The new spelling becomes the page's one; the old one and other names stay as they are.
assert.equal(envKey("UTSUSHI_TRACE"), "THESEUS_TRACE");
assert.equal(envKey("THESEUS_TRACE"), "THESEUS_TRACE");
assert.equal(envKey("DXL_LOG"), "DXL_LOG");
assert.equal(envKey("utsushi_trace"), "utsushi_trace");

// ?env. parameters, in the URL's order, either spelling; other parameters ignored.
assert.deepEqual(envParams(p("exe=dxd_prog&env.UTSUSHI_SCREEN=auto&env.THESEUS_TRACE=%2B&args=x&env.FOO=1")), [
  ["THESEUS_SCREEN", "auto"],
  ["THESEUS_TRACE", "+"],
  ["FOO", "1"],
]);
assert.deepEqual(envParams(p("")), []);

// Both spellings of one variable: one name, so the later wins (host::env_var's last set).
const both = envParams(p("env.THESEUS_SCREEN=640x480&env.UTSUSHI_SCREEN=800x600"));
assert.deepEqual(both.map(([k]) => k), ["THESEUS_SCREEN", "THESEUS_SCREEN"]);
assert.equal(both.at(-1)[1], "800x600");

// A flag set in either spelling (?env.THESEUS_GL_STATS).
assert.ok(hasEnvParam(p("env.UTSUSHI_GL_STATS"), "THESEUS_GL_STATS"));
assert.ok(hasEnvParam(p("env.THESEUS_GL_STATS="), "THESEUS_GL_STATS"));
assert.ok(hasEnvParam(p("env.THESEUS_GL_STATS"), "UTSUSHI_GL_STATS"));
assert.ok(!hasEnvParam(p("env.THESEUS_GL_STATSX&GL_STATS"), "THESEUS_GL_STATS"));

// The page uses it: the program's defaults and the URL's overrides through envKey/envParams
// (host.ts), and the GL statistics flag in either spelling (host.ts, webgl.ts).
const host = readFileSync(new URL("./host.ts", import.meta.url), "utf8");
const webgl = readFileSync(new URL("./webgl.ts", import.meta.url), "utf8");
assert.match(host, /for \(const \[key, value\] of envParams\(params\)\) env\.push\(\[key, value\]\)/, "host.ts: ?env. through envParams");
assert.match(host, /\(program\.env \?\? \[\]\)\.map\(\(\[k, v\]\)[^=]*=> \[envKey\(k\), v\]\)/, "host.ts: the program's defaults through envKey");
assert.doesNotMatch(host, /startsWith\("env\."\)/, "host.ts: no ?env. parsing of its own");
assert.doesNotMatch(host + webgl, /\.has\("env\.THESEUS_/, "?env. flags read through hasEnvParam");
assert.match(host, /hasEnvParam\(new URLSearchParams\((window\.)?location\.search\), "THESEUS_GL_STATS"\)/, "host.ts: GL_STATS in either spelling");
assert.match(webgl, /hasEnvParam\(new URLSearchParams\((window\.)?location\.search\), "THESEUS_GL_STATS"\)/, "webgl.ts: GL_STATS in either spelling");
console.log("envname_test: ok");

// Browser automation (navigator.webdriver) marks the run unattended; a player's browser doesn't.
const { runEnv } = await import("./envname.ts");
assert.deepEqual(runEnv({ webdriver: true }), [["THESEUS_UNATTENDED", "1"]]);
assert.deepEqual(runEnv({ webdriver: false }), []);
assert.deepEqual(runEnv({}), []);
assert.deepEqual(runEnv(undefined), []);

// THESEUS_INPUT_URL: the route from a same-origin file before boot; inline THESEUS_INPUT wins; every
// failure throws with the URL in the message (main() puts it on the page).
{
  const { inputFromUrl } = await import("./envname.ts");
  const base = "https://games.example/crysis/play.html?game=crysis";
  const asked = [];
  const answer = (status, body) => async (url) => {
    asked.push(url);
    return { ok: status >= 200 && status < 300, status, body: new Response(body).body };
  };
  const envOf = (q) => envParams(p(q));
  // Nothing asked for: nothing fetched.
  assert.deepEqual(await inputFromUrl(envOf("env.THESEUS_GL_STATS=1"), base, answer(200, "x")), []);
  assert.deepEqual(asked, []);
  // Relative to the page, either spelling, the text trimmed.
  assert.deepEqual(await inputFromUrl(envOf("env.UTSUSHI_INPUT_URL=routes/crysis-h82.input"), base, answer(200, "  wait:2 key:space\n")), [
    ["THESEUS_INPUT", "wait:2 key:space"],
  ]);
  assert.deepEqual(asked, ["https://games.example/crysis/routes/crysis-h82.input"]);
  // Root-relative and absolute same-origin URLs are fine; the last THESEUS_INPUT_URL wins.
  asked.length = 0;
  await inputFromUrl(envOf("env.THESEUS_INPUT_URL=a.input&env.THESEUS_INPUT_URL=/r/b.input"), base, answer(200, "wait:1"));
  assert.deepEqual(asked, ["https://games.example/r/b.input"]);
  // An inline route wins, in either order, nothing is fetched, and the console says so.
  asked.length = 0;
  const warned = [];
  const warn = console.warn;
  console.warn = (m) => warned.push(m);
  assert.deepEqual(await inputFromUrl(envOf("env.THESEUS_INPUT=wait:1&env.THESEUS_INPUT_URL=r.input"), base, answer(200, "x")), []);
  assert.deepEqual(await inputFromUrl(envOf("env.THESEUS_INPUT_URL=r.input&env.UTSUSHI_INPUT=wait:1"), base, answer(200, "x")), []);
  assert.deepEqual(await inputFromUrl(envOf("env.THESEUS_INPUT=wait:1"), base, answer(200, "x")), []);
  console.warn = warn;
  assert.deepEqual(asked, []);
  assert.deepEqual(warned, Array(2).fill("THESEUS_INPUT_URL r.input: ignored, THESEUS_INPUT is set"));
  // Failures: the URL in the message, never a silent run without the route.
  const fails = async (q, fetchFn, re) => {
    await assert.rejects(inputFromUrl(envOf(q), base, fetchFn), (e) => {
      assert.match(e.message, re);
      return true;
    });
  };
  await fails("env.THESEUS_INPUT_URL=https://other.example/r.input", answer(200, "x"), /THESEUS_INPUT_URL https:\/\/other\.example\/r\.input: not the page's origin \(https:\/\/games\.example\)/);
  await fails("env.THESEUS_INPUT_URL=//other.example/r.input", answer(200, "x"), /other\.example\/r\.input: not the page's origin/);
  // The same host on another scheme or port is another origin too.
  await fails("env.THESEUS_INPUT_URL=http://games.example/r.input", answer(200, "x"), /http:\/\/games\.example\/r\.input: not the page's origin/);
  await fails("env.THESEUS_INPUT_URL=https://games.example:8443/r.input", answer(200, "x"), /:8443\/r\.input: not the page's origin/);
  // A malformed URL names the variable.
  await fails("env.THESEUS_INPUT_URL=https://[bad/r.input", answer(200, "x"), /^THESEUS_INPUT_URL https:\/\/\[bad\/r\.input: not a valid URL$/);
  assert.deepEqual(asked, [], "refused before any fetch");
  await fails("env.THESEUS_INPUT_URL=r.input", answer(200, " \n"), /r\.input: empty, no route in it/);
  await fails("env.THESEUS_INPUT_URL=routes/gone.input", answer(404, "Not found"), /THESEUS_INPUT_URL https:\/\/games\.example\/crysis\/routes\/gone\.input: HTTP 404/);
  await fails("env.THESEUS_INPUT_URL=r.input", async () => { throw new TypeError("Failed to fetch"); }, /THESEUS_INPUT_URL https:\/\/games\.example\/crysis\/r\.input: TypeError: Failed to fetch/);
  await fails("env.THESEUS_INPUT_URL=r.input", answer(200, "<!doctype html><title>x</title>"), /r\.input: an HTML page, not a route/);
  // With the platform's fetch and a real server: a redirect (even one ending in a good route), an
  // answer or a body that never comes, and a file too long for a route are refused; a route in
  // several chunks, split inside a character, is read whole, and one cut inside a character ends
  // in U+FFFD (the decoder's last flush), not silently short.
  {
    const { createServer } = await import("node:http");
    const { ROUTE_MAX_BYTES } = await import("./envname.ts");
    let sent = 0;
    const server = createServer((req, res) => {
      if (req.url === "/moved") res.writeHead(302, { location: "/good" }).end();
      else if (req.url === "/hang") return;
      else if (req.url === "/hangbody") res.writeHead(200).write("wait:1 ");
      else if (req.url === "/endless") {
        const more = () => {
          // Counted as handed over, before write() says whether to wait for "drain": counting only
          // writes that returned true counted nothing once the socket was full (issue 2755).
          while (!res.destroyed) {
            const more = res.write(Buffer.alloc(65536, "a"));
            sent += 65536;
            if (!more) break;
          }
        };
        res.on("drain", more);
        more();
      } else if (req.url === "/max") res.end("a".repeat(ROUTE_MAX_BYTES));
      else if (req.url === "/cutend") res.end(Buffer.concat([Buffer.from("wait:1 key:A "), Buffer.from([0xc3])]));
      else {
        const b = Buffer.from("wait:1 type:\u00e9 key:A");
        const cut = b.indexOf(0xc3) + 1;
        res.write(b.subarray(0, cut));
        setTimeout(() => res.end(b.subarray(cut)), 50);
      }
    });
    await new Promise((r) => server.listen(0, "127.0.0.1", r));
    const at = `http://127.0.0.1:${server.address().port}`;
    const get = (path, ms) => inputFromUrl([["THESEUS_INPUT_URL", path]], `${at}/play.html`, (u, init) => fetch(u, init), ms);
    // A wait that must end by itself (inputFromUrl's own timeout) fails the test after `ms`
    // instead of hanging it when it doesn't (issue 2755).
    const within = (promise, ms, what) => {
      let timer;
      const late = new Promise((_, no) => {
        timer = setTimeout(() => no(new Error(`${what}: still waiting after ${ms} ms`)), ms);
      });
      return Promise.race([promise, late]).finally(() => clearTimeout(timer));
    };
    try {
      assert.deepEqual(await get("good"), [["THESEUS_INPUT", "wait:1 type:\u00e9 key:A"]]);
      assert.equal((await get("max"))[0][1].length, ROUTE_MAX_BYTES);
      await assert.rejects(get("moved"), /THESEUS_INPUT_URL http.*\/moved: TypeError/);
      assert.deepEqual(await get("cutend"), [["THESEUS_INPUT", "wait:1 key:A \ufffd"]]);
      await assert.rejects(within(get("hang", 200), 5000, "hang"), /\/hang: TimeoutError/);
      await assert.rejects(within(get("hangbody", 200), 5000, "hangbody"), /\/hangbody: TimeoutError/);
      await assert.rejects(within(get("endless"), 20000, "endless"), /\/endless: Error: longer than 1048576 bytes, not a route/);
      // The server got past the cap (so `sent` counts), and the page stopped reading soon after
      // it: the socket's buffers hold a few MB at most, far below 16 MB.
      assert.ok(sent > ROUTE_MAX_BYTES, `the server sent past the cap (${sent} bytes)`);
      assert.ok(sent < 16 * ROUTE_MAX_BYTES, `the rest isn't read (${sent} bytes sent)`);
    } finally {
      server.closeAllConnections();
      server.close();
    }
  }
  // host.ts passes the request's settings on, and asks for it after the ?env. variables, with the page's URL as the base.
  assert.match(host, /for \(const \[key, value\] of envParams\(params\)\) env\.push\(\[key, value\]\);\n(\s*\/\/.*\n)*\s*env\.push\(\.\.\.\(await inputFromUrl\(env, location\.href, \(url, init\) => fetch\(url, init\)\)/, "host.ts: THESEUS_INPUT_URL after ?env.");
  console.log("envname_test: THESEUS_INPUT_URL ok");
}
