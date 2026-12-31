import sys, time
sys.path.insert(0, r'E:\Project\CoreDesk-Engine\CoreDesk-Engine\theme-work')
from verify import *

def open_start():
    # start logo hit slot — verified empirically around x 1584, band y center 1968
    click(1584, 1968)
    time.sleep(1.0)
    return panel('CoreDesk Start')

hwnd = open_start()
print('1. start open:', bool(hwnd))
if not hwnd:
    raise SystemExit(1)
capture(hwnd, TW + r'\v1-start-default.png')

# 2. click search box and type
x, y = dip_xy(hwnd, 235, 51)
click(x, y)
time.sleep(0.4)
type_text('br')
time.sleep(0.9)
capture(hwnd, TW + r'\v2-search-br.png')
print('2. search typed')

# 3. escape clears search
key(27)
time.sleep(0.6)
capture(hwnd, TW + r'\v3-after-esc.png')
print('3. esc pressed')

# 4. pinned toggle
x, y = dip_xy(hwnd, 358, 107)
click(x, y)
time.sleep(0.8)
capture(hwnd, TW + r'\v4-pinned-tab.png')
print('4. pinned toggle clicked')

# 5. toggle back to all apps
click(x, y)
time.sleep(0.8)

# 6. power menu
x, y = dip_xy(hwnd, 403, 571)
click(x, y)
time.sleep(0.8)
capture(hwnd, TW + r'\v6-power-menu.png')
print('6. power menu clicked')
