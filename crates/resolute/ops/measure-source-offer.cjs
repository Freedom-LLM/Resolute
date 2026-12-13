const {chromium} = require('playwright');

async function main() {
  const browser = await chromium.launch({headless: true, executablePath: process.env.CHROMIUM_PATH});
  try {
    const page = await browser.newPage();
    page.setDefaultTimeout(10000);
    await page.route('**/*', route => {
      const request = route.request();
      const pathname = new URL(request.url()).pathname;
      const permitted = ['GET', 'HEAD'].includes(request.method()) || ['/api/hello', '/api/bye'].includes(pathname);
      if (!permitted) console.log(`BLOCKED non-read request ${request.method()} ${pathname}`);
      return permitted ? route.continue() : route.abort();
    });
    page.on('console', msg => console.log(`BROWSER ${msg.type()} ${msg.text()}`));
    const url = process.argv[2] || 'http://127.0.0.1:1776/';
    const response = await page.goto(url, {waitUntil: 'networkidle', timeout: 20000});
    console.log(`HTTP ${response.status()} ${response.url()}`);
    console.log('RENDERED TEXT\n' + await page.locator('body').innerText());
    const links = await page.locator('a').evaluateAll(nodes => nodes.map(n => ({text: n.innerText, href: n.href})));
    console.log('RENDERED LINKS\n' + JSON.stringify(links, null, 2));
    console.log('BUTTON LABELS\n' + JSON.stringify(await page.locator('button').allTextContents()));
    const offers = links.filter(link => /source|github|gitlab|codeberg/i.test(link.text + ' ' + link.href));
    if (!offers.length) {
      console.log('OBSERVATION no source offer link in the rendered landing interface; authenticated or hidden views and source completeness NOT MEASURED. This does not establish that an offer is absent from the whole product.');
      process.exitCode = 1;
    } else {
      for (const offer of offers) {
        try {
          const fetched = await page.request.get(offer.href, {timeout: 15000});
          console.log(`SOURCE CANDIDATE ${JSON.stringify(offer)} HTTP=${fetched.status()} content-type=${fetched.headers()['content-type']}`);
          console.log((await fetched.text()).slice(0, 1000));
        } catch (error) { console.log(`SOURCE CANDIDATE UNREACHABLE ${offer.href} ${error.message}`); }
      }
      console.log('NOT MEASURED whether candidate source exactly corresponds to the running executable and includes every required build input');
      process.exitCode = 2;
    }
  } finally { await browser.close(); }
}
main().catch(error => {console.error(`NOT MEASURED browser failure: ${error.message}`); process.exitCode = 2;});
