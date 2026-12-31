content = open('theme-work/verify.py', encoding='utf8').read()
old = """def type_text(text):
    for ch in text:
        u.keybd_event(ord(ch.upper()), 0, 0, 0)
        time.sleep(0.03)
        u.keybd_event(ord(ch.upper()), 0, 2, 0)
        time.sleep(0.05)"""
new = """class KEYBDINPUT(ctypes.Structure):
    _fields_ = [('wVk', w.WORD), ('wScan', w.WORD), ('dwFlags', w.DWORD), ('time', w.DWORD), ('dwExtraInfo', ctypes.POINTER(ctypes.c_ulong))]

class INPUT_union(ctypes.Union):
    _fields_ = [('ki', KEYBDINPUT)]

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
        time.sleep(0.04)"""
assert old in content, 'pattern not found'
content = content.replace(old, new)
open('theme-work/verify.py', 'w', encoding='utf8').write(content)
print('harness updated')
