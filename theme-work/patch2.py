content = open('theme-work/verify.py', encoding='utf8').read()
old = """class INPUT_union(ctypes.Union):
    _fields_ = [('ki', KEYBDINPUT)]"""
new = """class INPUT_union(ctypes.Union):
    _fields_ = [('ki', KEYBDINPUT), ('pad', ctypes.c_ubyte * 32)]"""
assert old in content
content = content.replace(old, new)
open('theme-work/verify.py', 'w', encoding='utf8').write(content)

# sanity: verify sizes match real x64 INPUT (40 bytes)
exec(compile(open('theme-work/verify.py', encoding='utf8').read().split('def panel')[0].replace('import ctypes, ctypes.wintypes as w, time, subprocess, sys', 'import ctypes, ctypes.wintypes as w'), '<x>', 'exec'))
print('INPUT size:', ctypes.sizeof(INPUT), '(expect 40)')
