"""Bake gallery preview photos for the shell-style catalogs (taskbar, start
menu, notification center) by cycling the REAL shell through each style on a
throwaway portable instance and capturing the screen region the style shapes.

Why this exists: shell styles are XAML targetStyles applied inside the live
explorer.exe / StartMenuExperienceHost / ShellExperienceHost — there is no
faithful offscreen render, so the catalog photos are captured from the real
shell once at dev time and shipped in `styles/<Category>/<id>.preview.png`.

DISRUPTIVE BY NATURE — the machine's actual taskbar flashes through every
style while the sweep runs (~10 minutes for all three families). Run it on a
dev machine that is not in use. The sweep applies through a portable test
instance (`--instance`), never the production one, and restores the stock
style in a finally guard; the production instance re-asserts its own armed
style on its next apply boundary (a settings save or shell restart — toggle
it once through the production CLI if a bake left the taskbar stock).

Usage:
  python scripts/bake-shell-previews.py --family taskbar [--limit 3] [--only Aeris]
  python scripts/bake-shell-previews.py --family all
"""
import argparse
import ctypes
import ctypes.wintypes as wt
import io
import json
import os
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
CLI = ROOT / '.cache' / 'capture-live' / 'bin' / 'coredesk-cli.exe'
if not CLI.is_file():
    CLI = ROOT / 'target' / 'release' / 'coredesk-cli.exe'

# Physical pixels per logical pixel — capture in physical space so the photos
# are crisp regardless of the machine's scale factor.
ctypes.windll.user32.SetProcessDPIAware()


def screen_size():
    return ctypes.windll.user32.GetSystemMetrics(0), ctypes.windll.user32.GetSystemMetrics(1)


FAMILIES = {
    'taskbar': {
        'dir': 'Taskbar style',
        'key': 'taskbarStyle',
    },
    'startmenu': {
        'dir': 'Start Menu style',
        'key': 'startMenuStyle',
    },
    'notifcenter': {
        'dir': 'Notification Center style',
        'key': 'notificationCenterStyle',
    },
}

# Settle times: the XAML re-render after a WM_COPYDATA theme delivery is fast
# but not instant — a capture one frame early photographs the previous style.
APPLY_SETTLE_S = 2.6
MENU_OPEN_S = 1.6
MENU_CLOSE_S = 0.8

user32 = ctypes.windll.user32
KEYEVENTF_KEYUP = 0x0002
VK_LWIN = 0x5B
VK_ESCAPE = 0x1B
VK_RETURN = 0x0D
# Win11 notification center: Win+N. Quick settings (Win+A) is NOT the panel
# the notification-center styler themes.
VK_N = 0x4E


def press_key(vk, hold=0.05):
    user32.keybd_event(vk, 0, 0, 0)
    time.sleep(hold)
    user32.keybd_event(vk, 0, KEYEVENTF_KEYUP, 0)


def press_win_combo(vk):
    user32.keybd_event(VK_LWIN, 0, 0, 0)
    time.sleep(0.05)
    user32.keybd_event(vk, 0, 0, 0)
    time.sleep(0.05)
    user32.keybd_event(vk, 0, KEYEVENTF_KEYUP, 0)
    time.sleep(0.03)
    user32.keybd_event(VK_LWIN, 0, KEYEVENTF_KEYUP, 0)


def cli_set(instance, key, value):
    args = [str(CLI)]
    if instance:
        args += ['--instance', instance]
    args += ['settings', 'set', key, value]
    r = subprocess.run(args, capture_output=True, text=True, timeout=30)
    if r.returncode != 0:
        raise RuntimeError(f'cli set {key} failed: {r.stdout[:200]} {r.stderr[:200]}')
    return json.loads(r.stdout)


def capture(bbox):
    from PIL import ImageGrab
    return ImageGrab.grab(bbox=bbox, all_screens=False)


def taskbar_bbox(w, h):
    # Full-width strip: the taskbar plus a thin slice of the desktop above,
    # so transparency/blur styles read against real content. The taskbar is
    # 48 logical px, which is ~6.7 % of the logical height at any scale
    # factor — the physical fraction is the same, so a fixed-height ratio
    # covers taskbar plus margin whatever the DPI.
    strip = int(h * 0.085)
    return (0, h - strip, w, h)


def startmenu_bbox(w, h):
    # Win11 centers the menu horizontally, anchored just above the taskbar.
    # Generous fixed frame around that — consistent framing beats tight crops
    # for a catalog (the tile comparison stays honest).
    mw = int(w * 0.46)
    mh = int(h * 0.72)
    x0 = (w - mw) // 2
    y0 = h - mh - int(h * 0.04)
    return (x0, max(0, y0), x0 + mw, h - int(h * 0.02))


def notifcenter_bbox(w, h):
    # Notification center is a right-anchored panel above the taskbar corner.
    pw = int(w * 0.30)
    ph = int(h * 0.80)
    return (w - pw - int(w * 0.01), h - ph - int(h * 0.03), w - int(w * 0.005), h - int(h * 0.02))


def bake_family(family, instance, limit=None, only=None, keep_open=False):
    spec = FAMILIES[family]
    catalog = ROOT / 'styles' / spec['dir']
    ids = sorted(p.stem for p in catalog.glob('*.json'))
    if only:
        ids = [i for i in ids if i == only]
    if limit:
        ids = ids[:limit]
    if not ids:
        print(f'{family}: nothing to bake')
        return []
    print(f'{family}: {len(ids)} styles')
    w, h = screen_size()
    written = []
    prev_hash = None
    for n, sid in enumerate(ids, 1):
        try:
            cli_set(instance, spec['key'], sid)
        except Exception as e:
            print(f'  [{n}/{len(ids)}] {sid}: CLI apply failed — {e}')
            continue
        time.sleep(APPLY_SETTLE_S)
        opened = False
        if family == 'startmenu':
            press_key(VK_LWIN)
            opened = True
            time.sleep(MENU_OPEN_S)
        elif family == 'notifcenter':
            press_win_combo(VK_N)
            opened = True
            time.sleep(MENU_OPEN_S)
        bbox = {'taskbar': taskbar_bbox, 'startmenu': startmenu_bbox, 'notifcenter': notifcenter_bbox}[family](w, h)
        img = capture(bbox)
        if opened:
            press_key(VK_ESCAPE)
            time.sleep(MENU_CLOSE_S)
        # Uniform-width output: downscale so the catalog tiles load fast —
        # the taskbar strip is several thousand physical pixels wide at 4K.
        target_w = 1440 if family == 'taskbar' else 720
        if img.width > target_w:
            img = img.resize((target_w, int(img.height * target_w / img.width)), 1)
        # Apply-detection guard: an unchanged capture two styles in a row
        # means the apply never landed (or the two styles genuinely share a
        # look — warn and let a human judge from the contact sheet).
        import hashlib
        digest = hashlib.md5(img.tobytes()).hexdigest()
        note = ''
        if digest == prev_hash:
            note = '  ⚠ identical to previous capture — apply may not have landed'
        prev_hash = digest
        dest = catalog / f'{sid}.preview.png'
        img.save(dest, 'PNG', optimize=True)
        print(f'  [{n}/{len(ids)}] {sid}: {dest.stat().st_size // 1024}KB{note}')
        written.append(sid)
    return written


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--family', choices=list(FAMILIES) + ['all'], default='all')
    ap.add_argument('--instance', default='previewtest')
    ap.add_argument('--limit', type=int)
    ap.add_argument('--only')
    args = ap.parse_args()

    families = list(FAMILIES) if args.family == 'all' else [args.family]
    originals = {}
    try:
        for fam in families:
            bake_family(fam, args.instance, args.limit, args.only)
    finally:
        # Stock restore no matter how the sweep died — a bake that exits
        # leaving the shell themed strands the user in a foreign taskbar.
        for fam in families:
            try:
                cli_set(args.instance, FAMILIES[fam]['key'], '')
                print(f'{fam}: restored stock on the test instance')
            except Exception as e:
                print(f'{fam}: restore failed — {e}; set the style back by hand!')


if __name__ == '__main__':
    main()
