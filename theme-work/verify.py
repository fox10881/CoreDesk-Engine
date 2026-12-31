import ctypes, ctypes.wintypes as w, time, subprocess, sys

u = ctypes.windll.user32
g = ctypes.windll.gdi32
u.SetProcessDpiAwarenessContext(ctypes.c_void_p(-4))

def panel(kind):
    return u.FindWindowW('CoreDeskEngine.PreviewPanel', kind)

def click(x, y):
    u.SetCursorPos(int(x), int(y))
    time.sleep(0.08)
    u.mouse_event(0x0002, 0, 0, 0, 0)
    time.sleep(0.04)
    u.mouse_event(0x0004, 0, 0, 0, 0)

def rclick(x, y):
    u.SetCursorPos(int(x), int(y))
    time.sleep(0.08)
    u.mouse_event(0x0008, 0, 0, 0, 0)
    time.sleep(0.04)
    u.mouse_event(0x0010, 0, 0, 0, 0)

class KEYBDINPUT(ctypes.Structure):
    _fields_ = [('wVk', w.WORD), ('wScan', w.WORD), ('dwFlags', w.DWORD), ('time', w.DWORD), ('dwExtraInfo', ctypes.POINTER(ctypes.c_ulong))]

class INPUT_union(ctypes.Union):
    _fields_ = [('ki', KEYBDINPUT), ('pad', ctypes.c_ubyte * 32)]

class INPUT(ctypes.Structure):
    _fields_ = [('type', w.DWORD), ('u', INPUT_union)]

def type_text(text):
    # unicode injection bypasses the active keyboard layout (system may be Arabic)
    for ch in text:
        for flags in (0x0004, 0x0004 | 0x0002):  # UNICODE, then UNICODE|KEYUP
            inp = INPUT()
            inp.type = 1
            inp.u.ki = KEYBDINPUT(0, ord(ch), flags, 0, None)
            u.SendInput(1, ctypes.byref(inp), ctypes.sizeof(inp))
            time.sleep(0.03)
        time.sleep(0.04)

def key(vk):
    u.keybd_event(vk, 0, 0, 0)
    time.sleep(0.03)
    u.keybd_event(vk, 0, 2, 0)
    time.sleep(0.05)

def capture(hwnd, out):
    r = w.RECT()
    u.GetWindowRect(hwnd, ctypes.byref(r))
    wid, hei = r.right - r.left, r.bottom - r.top
    hdc = u.GetWindowDC(hwnd)
    mdc = g.CreateCompatibleDC(hdc)
    bmp = g.CreateCompatibleBitmap(hdc, wid, hei)
    g.SelectObject(mdc, bmp)
    u.PrintWindow(hwnd, mdc, 2)
    class BITMAPINFOHEADER(ctypes.Structure):
        _fields_ = [('biSize', w.DWORD), ('biWidth', w.LONG), ('biHeight', w.LONG), ('biPlanes', w.WORD), ('biBitCount', w.WORD), ('biCompression', w.DWORD), ('biSizeImage', w.DWORD), ('biXPelsPerMeter', w.LONG), ('biYPelsPerMeter', w.LONG), ('biClrUsed', w.DWORD), ('biClrImportant', w.DWORD)]
    bmi = BITMAPINFOHEADER()
    bmi.biSize = ctypes.sizeof(BITMAPINFOHEADER)
    bmi.biWidth = wid; bmi.biHeight = -hei; bmi.biPlanes = 1; bmi.biBitCount = 32; bmi.biCompression = 0
    buf = (ctypes.c_ubyte * (wid * hei * 4))()
    g.GetDIBits(mdc, bmp, 0, hei, buf, ctypes.byref(bmi), 0)
    from PIL import Image
    Image.frombytes('RGBA', (wid, hei), bytes(buf), 'raw', 'BGRA').save(out)
    g.DeleteObject(bmp); g.DeleteDC(mdc); u.ReleaseDC(hwnd, hdc)
    return out

def dip_xy(hwnd, x_dip, y_dip, scale=3.0):
    r = w.RECT()
    u.GetWindowRect(hwnd, ctypes.byref(r))
    return (r.left + x_dip * scale, r.top + y_dip * scale)

TW = r'E:\Project\CoreDesk-Engine\CoreDesk-Engine\theme-work'


def capture_band(out=TW + r"\band-scan.png"):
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
