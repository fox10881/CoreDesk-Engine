content = open('theme-work/verify.py', encoding='utf8').read()
addition = '''

def capture_band(out=TW + r"\\band-scan.png"):
    hwnd = u.FindWindowW("CoreDeskEngine.NativeBand", None)
    if not hwnd:
        return None
    capture(hwnd, out)
    return out


def find_red_logo(path):
    """locate the PBZ start logo (distinctive saturated red) — returns screen x,y center"""
    from PIL import Image
    img = Image.open(path).convert("RGB")
    wpx, hpx = img.size
    px = img.load()
    xs, ys = [], []
    for yy in range(0, hpx, 2):
        for xx in range(0, wpx, 2):
            r, g, b = px[xx, yy]
            if r > 140 and g < 70 and b < 70:
                xs.append(xx)
                ys.append(yy)
    if len(xs) < 30:
        return None
    # band window origin — logo center in screen coords
    import ctypes.wintypes as w2
    hwnd = u.FindWindowW("CoreDeskEngine.NativeBand", None)
    r = w2.RECT()
    u.GetWindowRect(hwnd, ctypes.byref(r))
    return (r.left + sum(xs) / len(xs), r.top + sum(ys) / len(ys))


def open_start_robust():
    path = capture_band()
    if not path:
        return 0
    pos = find_red_logo(path)
    if not pos:
        print("logo not found")
        return 0
    click(pos[0], pos[1])
    time.sleep(1.0)
    return panel("CoreDesk Start")
'''
open('theme-work/verify.py', 'w', encoding='utf8').write(content + addition)
print('harness extended')
