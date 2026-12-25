// Run in an isolated directory beside signed inputs and control.json.
// Only same-origin requests to the pinned container may leave Chromium.
'use strict';
const assert = require('node:assert/strict');
const fs = require('node:fs');
const { chromium } = require('playwright-core');
const { base, sha, version, events, total } = JSON.parse(fs.readFileSync('control.json'));
const origin = new URL(base);
assert.equal(origin.hostname, '127.0.0.1');
assert.equal(origin.protocol, 'http:');
assert.equal(base, origin.origin + '/');
const ledger = fs.readFileSync('events.jsonl');
const key = fs.readFileSync('workshop.pub');
const input = (name, buffer) => ({ name, buffer, mimeType: 'application/octet-stream' });

async function sample(browser, width) {
  const page = await browser.newPage({
    viewport: { width, height: 900 }, locale: 'zh-CN', serviceWorkers: 'block',
  });
  page.setDefaultTimeout(7000);
  const fields = ['ledger', 'key'].map(id => page.locator('#' + id));
  const counts = () => Promise.all(fields.map(el => el.evaluate(e => e.files.length)));
  let sent = 0;
  let unexpected = 0;
  let errors = 0;
  page.on('pageerror', () => { errors++; });
  page.on('websocket', () => { unexpected++; });
  page.on('popup', () => { unexpected++; });
  await page.route('**/*', r => {
    const req = r.request();
    const url = new URL(req.url());
    if (url.origin === origin.origin && !url.search) {
      if (req.method() === 'GET' && ['/', '/app.js', '/app.css', '/favicon.ico'].includes(url.pathname)) {
        return r.continue();
      }
      if (req.method() === 'POST' && url.pathname === '/api/audit' && sent === 0
          && !req.headers().authorization && !req.headers().cookie) {
        const data = req.postDataJSON();
        if (Object.keys(data).length === 2 && data.jsonl === ledger.toString()
            && data.public_key === key.toString()) {
          sent++;
          return r.continue();
        }
      }
    }
    unexpected++;
    return r.abort();
  });
  async function verifyTarget() {
    const response = await page.request.get(base + 'version', { maxRedirects: 0 });
    assert.equal(response.status(), 200);
    assert.deepEqual(await response.json(), { git_sha: sha, version });
  }
  await verifyTarget();
  assert.equal((await page.goto(base)).status(), 200);
  await fields[0].setInputFiles(input('events.jsonl', ledger));
  await fields[1].setInputFiles(input('workshop.pub', key));
  const before = await counts();
  assert.deepEqual(before, [1, 1]);
  const [reply] = await Promise.all([
    page.waitForResponse(r => r.url() === base + 'api/audit'),
    page.getByRole('button', { name: '核验并对账', exact: true }).click(),
  ]);
  assert.equal(reply.status(), 200);
  const data = await reply.json();
  assert(data.ok && data.events === events && data.total === total && data.duplicates === 0);
  await page.locator('#results').waitFor({ state: 'visible' });
  assert.equal(await page.locator('#events').innerText(), String(events));
  assert.equal(errors, 0);
  await page.getByRole('button', { name: '再次导入', exact: true }).click();
  await page.evaluate(() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(() => done()))));
  const after = await counts();
  const cleared = await page.locator('#results').isHidden()
    && await page.locator('#download').isHidden()
    && await page.evaluate(() => ['events', 'duplicates', 'total', 'dimensions', 'issues'].every(
      id => document.getElementById(id).textContent.trim() === ''));
  await verifyTarget();
  assert.equal(sent, 1);
  assert.equal(unexpected, 0);
  await page.close();
  return { width, before, after, cleared, errors };
}

(async () => {
  const browser = await chromium.launch({
    executablePath: '/usr/bin/chromium', headless: true,
    args: ['--disable-background-networking', '--disable-extensions', '--no-proxy-server',
      '--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1'],
  });
  try {
    const samples = [];
    for (const width of [1280, 390]) samples.push(await sample(browser, width));
    console.log(JSON.stringify({ chromium: browser.version(), samples }));
  } finally {
    await browser.close();
  }
})().catch(() => {
  // Browser assertion diagnostics can contain the private input. Never echo them.
  console.error('Browser prerequisites not satisfied. No observation recorded.');
  process.exitCode = 1;
});
