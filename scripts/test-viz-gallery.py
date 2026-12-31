"""Exercise the visualizer settings gallery with a non-mutating mock app bridge."""
import asyncio
import subprocess
from pathlib import Path
from playwright.async_api import async_playwright

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / '.cache' / 'viz-gallery-evidence'

async def main():
    OUT.mkdir(parents=True, exist_ok=True)
    server = subprocess.Popen(['node', 'scripts/test-settings-ui.mjs'], cwd=ROOT, stdout=subprocess.DEVNULL)
    try:
        async with async_playwright() as p:
            browser = await p.chromium.launch()
            page = await browser.new_page()
            for width, height in [(1280,900), (640,800), (390,844)]:
                await page.set_viewport_size({'width':width, 'height':height})
                await page.goto('http://127.0.0.1:43190/settings?language=en')
                await page.wait_for_function('window.testState && document.querySelector("#visualizerStyleSel").options.length > 1')
                await page.evaluate("document.querySelector('#vizPickerOpen').click()")
                await page.wait_for_function("document.querySelectorAll('#vizPickerChoices img').length > 5")
                assert await page.locator('#vizPickerConfirm').is_enabled()
                await page.locator('#vizPickerChoices [data-style-id="Spectrum Ribbons"]').click()
                assert await page.locator('#vizPickerChoices [data-style-id="Spectrum Ribbons"]').get_attribute('aria-pressed') == 'true'
                assert not await page.evaluate("window.testMessages.some(m=>m.type==='patchSettings')")
                await page.locator('#vizPickerConfirm').click()
                await page.wait_for_function("window.testState.settings.visualizerStyle === 'Spectrum Ribbons'")
                # cancel path: a second opening must not commit the new pick
                await page.evaluate("document.querySelector('#vizPickerOpen').click()")
                await page.locator('#vizPickerChoices [data-style-id="Bass Bloom"]').click()
                await page.locator('#vizPickerCancel').click()
                assert await page.evaluate("window.testState.settings.visualizerStyle") == 'Spectrum Ribbons'
                # layout: no horizontal overflow, photos visible with real height
                await page.evaluate("document.querySelector('#vizPickerOpen').click()")
                await page.locator('#vizPickerChoices img').first.wait_for()
                overflow = await page.locator('#vizPicker').evaluate('(el)=>el.scrollWidth>el.clientWidth+1')
                assert not overflow
                assert await page.locator('#vizPicker .clock-tile-photo').first.evaluate('(el)=>el.getBoundingClientRect().height > 100')
                assert await page.locator('#vizPicker .clock-tile-name').first.is_visible()
                await page.screenshot(path=str(OUT / f'{width}x{height}.png'))
                await page.keyboard.press('Escape')
                assert not await page.locator('#vizPicker').evaluate('(el)=>el.open')
                print(f'PASS {width}x{height}: viz photos, selection, confirm, cancel, escape, no overflow')
            await browser.close()
    finally:
        server.terminate()

if __name__ == '__main__':
    asyncio.run(main())
