// Who the site credits with the translation: Transludic (github.com/transludic/transludic), our fork of Evan
// Martin's Theseus. Theseus is acknowledged (built on, linked), but no page names or links it as what
// translates these games, which upstream Theseus can't do by itself.
// 1. site/index.html: the lede's translator link is Transludic's; the "is a compiler" paragraph, the
//    development branch and the footer's licence line name Transludic; one honest line says it is built
//    on Evan Martin's Theseus, linking evmar/theseus.
// 2. Every site page (site/*.html): any link to github.com/evmar/theseus is an acknowledgement ("built
//    on" / "fork of" just before it), never "by <a …theseus>"; the titles name Transludic, not Theseus.
// 3. No site page (site/*.html) names the old project name (Utsushi, renamed Transludic on 2026-12-09) or
//    links the old GitHub org utsushiapp, which is free for anyone to claim since the rename; no page
//    script (web/*.ts, web/site/*.ts, which build markup too) names that org. (The scripts keep the old
//    name in code identifiers, the UTSUSHI_ variable prefix, until the code rename.)
// (The credits pages are generated elsewhere, with their own checks: the hosted site's credits.html by
// the publisher's make_credits.py, deusex-web publish/test_gates.py; a converted build's by
// convert/convert.py credits(), convert/tests Credits.)
// Run: third_party/node22/bin/node web/credit_test.mjs
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";

const site = join(import.meta.dirname, "site");
const TRANSLUDIC = "https://github.com/transludic/transludic";
const THESEUS = "https://github.com/evmar/theseus";

const index = readFileSync(join(site, "index.html"), "utf8");
const text = (html) => html.replace(/<[^>]*>/g, "").replace(/\s+/g, " ");

// 1. The landing page.
const lede = /<p class="lede">([\s\S]*?)<\/p>/.exec(index)?.[1];
assert.ok(lede, "no lede");
const by = /x86 code by <a href="([^"]*)">([^<]*)<\/a>/.exec(lede);
assert.ok(by, `the lede names no translator: ${lede}`);
assert.equal(by[1], TRANSLUDIC, "the lede's translator link");
assert.equal(by[2], "Transludic", "the lede's translator");
assert.ok(new RegExp(`built on Evan Martin's <a href="${THESEUS}">Theseus</a>`).test(index), "the acknowledgement of Theseus, linked");
assert.ok(/<p>Transludic is a compiler\./.test(index), "the compiler paragraph names Transludic");
assert.ok(/a development branch of Transludic\./.test(index), "the development branch is Transludic's");
assert.ok(/<title>Transludic game demos<\/title>/.test(index), "the landing page's title");
assert.ok(/WebAssembly by Transludic,/.test(index), "the description meta");
const footer = /<footer>([\s\S]*?)<\/footer>/.exec(index)?.[1] ?? "";
// The licence line: Apache-2.0 with the components under their own licences (NOTICE), not Apache-2.0 alone
// (some winapi files derive from Wine and are LGPL-2.1+; issue 600).
assert.ok(/Transludic, built on Theseus, is open source: Apache License 2\.0, with some components under their own licences \(LGPL-2\.1 or later from Wine, MIT, BSD, zlib, SGI-B\); see NOTICE\./.test(text(footer)), `the footer's licence line: ${text(footer)}`);
assert.ok(/<a href="https:\/\/github\.com\/transludic\/transludic\/blob\/main\/NOTICE">NOTICE<\/a>/.test(footer), "the footer links NOTICE");
assert.ok(!/open source under the Apache License 2\.0\./.test(text(footer)), "the footer claims Apache-2.0 for everything");
// What remains of "Theseus" in its text is the acknowledgement only.
for (const m of text(index).matchAll(/.{0,40}Theseus.{0,20}/g)) assert.ok(/built on (Evan Martin's )?Theseus/.test(m[0]), `Theseus named other than as what Transludic is built on: "${m[0]}"`);

// 2. Every page.
const pages = readdirSync(site).filter((f) => f.endsWith(".html"));
assert.ok(pages.includes("index.html") && pages.includes("play.html"), pages.join(" "));
for (const f of pages) {
  const html = readFileSync(join(site, f), "utf8");
  for (const m of html.matchAll(/(.{0,80})<a [^>]*href="https:\/\/github\.com\/evmar\/theseus[^"]*"/g))
    assert.ok(/(built on|fork of) (Evan Martin's )?$/.test(m[1]), `${f}: evmar/theseus linked other than as an acknowledgement: "${m[0]}"`);
  assert.ok(!/\bby <a [^>]*evmar\/theseus/.test(html), `${f}: Theseus credited as the translator`);
  const title = /<title>([^<]*)<\/title>/.exec(html)?.[1] ?? "";
  assert.ok(!/Theseus/.test(title), `${f}: title "${title}"`);
  // 3. The old name and the old org, in any case, anywhere in the page (text, links, attributes).
  for (const m of html.matchAll(/.{0,40}(utsushiapp|utsushi).{0,40}/gi)) assert.fail(`${f}: names the old project or links the old org: "${m[0]}"`);
}
assert.ok(/<title>Transludic<\/title>/.test(readFileSync(join(site, "play.html"), "utf8")), "the game page's title");
for (const dir of [import.meta.dirname, site])
  for (const f of readdirSync(dir).filter((n) => n.endsWith(".ts"))) {
    const m = /.{0,40}utsushiapp.{0,40}/i.exec(readFileSync(join(dir, f), "utf8"));
    assert.ok(!m, `${f}: names the old GitHub org: "${m?.[0]}"`);
  }
console.log("credit: ok");
