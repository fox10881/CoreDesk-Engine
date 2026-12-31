"""Compose the release-notes showcase images for the widget/effect galleries.

Three cards, one per gallery family, in the settings dialog's own visual
language — deep navy sheet, lighter tiles, rounded corners, caption strip:
  - clock-showcase.png    static grid (the clock previews are stills)
  - viz-showcase.png      animated APNG (frames re-composited per tile)
  - effects-showcase.png  animated APNG

The visualizer and effect factory previews are all six-frame APNG loops on
the same 100 ms cadence, so a grid of them re-composites frame-by-frame into
one animated sheet without any timing drift.
"""
import os
from pathlib import Path
from PIL import Image, ImageDraw, ImageFont, ImageOps

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / '.cache' / 'release-showcase'

BG = (18, 22, 34, 255)          # sheet navy
TILE_BG = (28, 34, 52, 255)     # tile fill
TILE_EDGE = (48, 58, 86, 255)   # hairline
CAPTION = (212, 220, 236, 255)  # tile caption
TITLE = (245, 248, 255, 255)
SUBTITLE = (141, 153, 178, 255)
RADIUS = 16

TILE_W = 440          # image width inside a tile
CAPTION_H = 46
PAD = 22              # outer margin
GAP = 20              # between tiles
HEADER_H = 96
COLS = 3

FONT_DIR = 'C:/Windows/Fonts'


def font(name, size):
    return ImageFont.truetype(os.path.join(FONT_DIR, name), size)


def rounded_paste(canvas, img, xy, radius):
    """Paste img with its corners rounded off against the canvas. The source's
    own alpha is first flattened over the tile fill — paste() with a mask
    would otherwise drop the source's transparent pixels in raw (black),
    which is not how the gallery composites a transparent widget."""
    flat = Image.new('RGBA', img.size, TILE_BG)
    flat.alpha_composite(img)
    mask = Image.new('L', img.size, 0)
    d = ImageDraw.Draw(mask)
    d.rounded_rectangle([0, 0, img.size[0] - 1, img.size[1] - 1], radius=radius, fill=255)
    canvas.paste(flat, xy, mask)


def fit(img, width):
    if img.width == width:
        return img
    h = round(img.height * width / img.width)
    return img.resize((width, h), Image.LANCZOS)


def tile_frames(entries, static=False):
    """Per tile: list of frames (1 for statics, 6 for APNGs) fitted to TILE_W."""
    tiles = []
    for label, path in entries:
        im = Image.open(path)
        n = getattr(im, 'n_frames', 1)
        frames = []
        for i in range(n):
            im.seek(i)
            frames.append(fit(im.convert('RGBA'), TILE_W))
        tiles.append({'label': label, 'frames': frames})
    return tiles


def compose(tiles, title, subtitle, dest, animated):
    rows = (len(tiles) + COLS - 1) // COLS
    # uniform image box per grid: tallest tile image sets the row height
    img_h = max(t['frames'][0].height for t in tiles)
    tile_h = img_h + CAPTION_H
    w = PAD * 2 + COLS * TILE_W + (COLS - 1) * GAP
    h = HEADER_H + PAD + rows * tile_h + (rows - 1) * GAP + PAD
    n_frames = max(len(t['frames']) for t in tiles) if animated else 1

    def draw_frame(idx):
        sheet = Image.new('RGBA', (w, h), BG)
        d = ImageDraw.Draw(sheet)
        # header
        d.text((PAD + 6, PAD + 4), title, font=font('segoeuib.ttf', 34), fill=TITLE)
        d.text((PAD + 6, PAD + 50), subtitle, font=font('segoeui.ttf', 18), fill=SUBTITLE)
        for n, t in enumerate(tiles):
            col, row = n % COLS, n // COLS
            x = PAD + col * (TILE_W + GAP)
            y = HEADER_H + row * (tile_h + GAP)
            # tile card
            d.rounded_rectangle([x - 2, y - 2, x + TILE_W + 1, y + tile_h + 1],
                                radius=RADIUS, fill=TILE_BG, outline=TILE_EDGE, width=2)
            frame = t['frames'][idx % len(t['frames'])]
            # center shorter images vertically inside the image box
            iy = y + (img_h - frame.height) // 2
            rounded_paste(sheet, frame, (x, iy), 12)
            # caption — centered in the strip
            cap = t['label']
            fnt = font('segoeui.ttf', 19)
            tw = d.textlength(cap, font=fnt)
            d.text((x + (TILE_W - tw) / 2, y + img_h + 10), cap, font=fnt, fill=CAPTION)
        return sheet.convert('RGB') if not animated else sheet

    OUT.mkdir(parents=True, exist_ok=True)
    if animated:
        frames = [draw_frame(i) for i in range(n_frames)]
        frames[0].save(dest, save_all=True, append_images=frames[1:],
                       duration=100, loop=0, disposal=1, blend=0, optimize=True)
    else:
        draw_frame(0).save(dest, 'PNG', optimize=True)
    print(f'{dest.name}: {w}x{h} {"apng x" + str(n_frames) if animated else "static"}')


def pick(directory, ids, ext):
    return [(label, str(ROOT / 'styles' / directory / f'{sid}.preview.png'))
            for sid, label in ids]


CLOCKS = [
    ('Glass Clock', 'Glass Clock'),
    ('Retro Split-Flap', 'Retro Split-Flap'),
    ('Luxury Skeleton Analog', 'Luxury Skeleton Analog'),
    ('Neon Chrono Rings', 'Neon Chrono Rings'),
    ('Isometric 3D Stack', 'Isometric 3D Stack'),
    ('Spider-Man 2', 'Spider-Man 2'),
]
VIZ = [
    ('Equalizer Skyline', 'Equalizer Skyline'),
    ('Spectrum Ribbons', 'Spectrum Ribbons'),
    ('Bass Bloom', 'Bass Bloom'),
    ('Neon Terrain', 'Neon Terrain'),
    ('Comet Trails', 'Comet Trails'),
    ('Pulse Lattice', 'Pulse Lattice'),
]
EFFECTS = [
    ('rain', 'Rainfall'),
    ('matrix', 'Matrix Rain'),
    ('sakura', 'Sakura Petals'),
    ('fireflies', 'Fireflies'),
    ('snow', 'Snowfall'),
    ('constellation', 'Constellation'),
]


def main():
    compose(tile_frames(pick('Clock Widget', CLOCKS, 'html')),
            'Clock Widget Gallery',
            'Every clock design photographed by the app itself — pick with confidence, not guesswork',
            OUT / 'gallery-clock-widgets.png', animated=False)
    compose(tile_frames(pick('Visualizer Widget', VIZ, 'html')),
            'Music Visualizer Gallery',
            'Animated previews fed by a synthetic spectrum — you see exactly how the bars dance',
            OUT / 'gallery-music-visualizers.png', animated=True)
    compose(tile_frames(pick('Live Effects', EFFECTS, 'json')),
            'Live Desktop Effects Gallery',
            'Real particles rendered offscreen by the actual engine — rain, embers and snow in motion',
            OUT / 'gallery-live-effects.png', animated=True)


if __name__ == '__main__':
    main()
