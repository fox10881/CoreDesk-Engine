"""Bake English clock photos once; the settings gallery only loads PNG images.

Usage: python scripts/capture-clock-thumbnails.py [clock-style-directory ...]
Requires Playwright with Chromium. Run again after editing a custom design.
"""
import asyncio
import re
import sys
from pathlib import Path
from playwright.async_api import async_playwright

SHIM = """<script>
window.COREDESK_LOCALE={locale:'en',translations:{}};
const NativeDate=Date;
window.Date=class extends NativeDate {
  constructor(...args){super(...(args.length?args:[2026,5,18,10,8,0]));}
  static now(){return new NativeDate(2026,5,18,10,8,0).getTime();}
};
const clockCallbacks=[];
Object.defineProperty(window,'chrome',{value:{webview:{
  addEventListener:(name,fn)=>{if(name==='message')clockCallbacks.push(fn)},
  postMessage:()=>{},removeEventListener:()=>{}
}}});
addEventListener('DOMContentLoaded',()=>{
  document.documentElement.lang='en';document.documentElement.dir='ltr';
  for(const fn of clockCallbacks){
    fn({data:{t:'clockStyle',adaptive:false,use24Hour:false}});
    fn({data:{t:'clockLocale',locale:'en',translations:{}}});
    fn({data:{t:'clockTheme',adaptive:false,use24Hour:false,isLightBackdrop:false}});
  }
});
</script>"""

async def main():
    roots = [Path(p) for p in sys.argv[1:]] or [Path(__file__).resolve().parents[1] / 'styles' / 'Clock Widget']
    async with async_playwright() as p:
        browser = await p.chromium.launch()
        page = await browser.new_page(viewport={"width":640,"height":360}, device_scale_factor=1)
        # Widget captures are isolated and never access the network or app bridge.
        await page.route('**/*', lambda route: route.abort())
        for root in roots:
            for file in sorted(root.glob('*.html')):
                await page.goto('about:blank')
                doc = file.read_text(encoding='utf-8-sig')
                doc = re.sub(r'<script\b[^>]*src=[^>]*>\s*</script>', '', doc, flags=re.I)
                doc = doc.replace('<!-- COREDESK_LOCALE -->','')
                doc = re.sub(r'(<head[^>]*>)', lambda m: m[0]+SHIM, doc, count=1, flags=re.I)
                await page.set_content(doc, wait_until='load')
                await page.evaluate('document.fonts.ready')
                await page.wait_for_timeout(160)
                await page.screenshot(path=str(file.with_suffix('.preview.png')), omit_background=True, animations='disabled')
                print(file.stem, flush=True)
        await browser.close()

if __name__ == '__main__':
    asyncio.run(main())
