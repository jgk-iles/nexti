// Spike: reference screenshots + timings in Chromium (stand-in for a system webview).
const { chromium } = require('playwright');
const fs = require('fs'), path = require('path');
(async () => {
  const dir = '/tmp/spike/cards';
  const files = fs.readdirSync(dir).filter(f => f.endsWith('.html')).sort();
  const t0 = Date.now();
  const browser = await chromium.launch({ args: ['--allow-file-access-from-files'] });
  const ctx = await browser.newContext({ viewport: { width: 600, height: 600 }, deviceScaleFactor: 2 });
  console.log(`browser launch: ${Date.now() - t0}ms`);
  for (const f of files) {
    const url = 'file://' + path.join(dir, f);
    const page = await ctx.newPage();
    const errs = [];
    page.on('pageerror', e => errs.push(e.message.slice(0, 80)));
    let s = Date.now();
    await page.goto(url, { waitUntil: 'load' });
    if (f.includes('mathjax')) await page.waitForFunction(() => window.MathJax && MathJax.startup && MathJax.startup.promise).then(() => page.evaluate(() => MathJax.startup.promise));
    const cold = Date.now() - s;
    await page.screenshot({ path: `/tmp/spike/out/${f.replace('.html', '')}.chromium.png`, fullPage: true });
    // warm: swap card body in place 20 times (how a reviewer would reuse one webview)
    const html = fs.readFileSync(path.join(dir, f), 'utf8');
    const body = (html.match(/<div id="qa">([\s\S]*)<\/div><\/body>/) || [, ''])[1];
    s = Date.now();
    for (let i = 0; i < 20; i++) {
      await page.evaluate(b => { const qa = document.getElementById('qa'); qa.innerHTML = b; void qa.offsetHeight;
        if (window.MathJax && MathJax.typesetPromise) return MathJax.typesetPromise([qa]); return new Promise(r => requestAnimationFrame(() => r())); }, body);
    }
    const warm = (Date.now() - s) / 20;
    console.log(`${f.padEnd(22)} cold=${cold}ms warm-swap=${warm.toFixed(1)}ms  js-errors=${errs.length}${errs.length ? ' [' + errs[0] + ']' : ''}`);
    await page.close();
  }
  await browser.close();
})();
