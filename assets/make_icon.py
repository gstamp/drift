"""Draw the Drift app icon (mirrors assets/drift.svg geometry).

A blue folder floating on a wave, with a navy rim so it reads on light, dark
and blue backgrounds. There is no backing tile. Each size is drawn on its own
at 4x and downsampled; below 32px the wave is left out and the folder fills
the square instead.
"""
from PIL import Image, ImageDraw

FOLDER_TOP = (92, 200, 245)
FOLDER_BOTTOM = (26, 134, 201)
WAVE = (42, 163, 224, 255)
RIM = (11, 58, 92, 255)
RIM_WIDTH = 6  # SVG units, before the 1.5x scale
SS = 4  # supersampling factor


def _cubic(p0, p1, p2, p3, steps=24):
    out = []
    for i in range(1, steps + 1):
        t = i / steps
        u = 1 - t
        out.append(
            (
                u**3 * p0[0] + 3 * u * u * t * p1[0] + 3 * u * t * t * p2[0] + t**3 * p3[0],
                u**3 * p0[1] + 3 * u * u * t * p1[1] + 3 * u * t * t * p2[1] + t**3 * p3[1],
            )
        )
    return out


def _quad(p0, p1, p2, steps=12):
    out = []
    for i in range(1, steps + 1):
        t = i / steps
        u = 1 - t
        out.append(
            (
                u * u * p0[0] + 2 * u * t * p1[0] + t * t * p2[0],
                u * u * p0[1] + 2 * u * t * p1[1] + t * t * p2[1],
            )
        )
    return out


def _folder_outline():
    # M56 90 Q56 74 72 74 H106 Q114 74 120 80 L128 90 H184 Q200 90 200 106 V170
    # C176 156 152 186 128 172 C104 158 80 186 56 172 Z
    pts = [(56, 90)]
    pts += _quad((56, 90), (56, 74), (72, 74))
    pts += [(106, 74)]
    pts += _quad((106, 74), (114, 74), (120, 80))
    pts += [(128, 90), (184, 90)]
    pts += _quad((184, 90), (200, 90), (200, 106))
    pts += [(200, 170)]
    pts += _cubic((200, 170), (176, 156), (152, 186), (128, 172))
    pts += _cubic((128, 172), (104, 158), (80, 186), (56, 172))
    return pts


def _water_line():
    # M56 200 C80 186 104 214 128 200 C152 186 176 214 200 200
    pts = [(56, 200)]
    pts += _cubic((56, 200), (80, 186), (104, 214), (128, 200))
    pts += _cubic((128, 200), (152, 186), (176, 214), (200, 200))
    return pts


def _vertical_gradient(size, top, bottom, y0, y1):
    grad = Image.new("RGBA", (size, size))
    gd = ImageDraw.Draw(grad)
    span = max(1.0, y1 - y0)
    for y in range(size):
        t = min(1.0, max(0.0, (y - y0) / span))
        c = tuple(round(a + (b - a) * t) for a, b in zip(top, bottom))
        gd.line((0, y, size, y), fill=c + (255,))
    return grad


def _stroke(draw, pts, color, width, closed=False):
    # Stamp round dabs along the path. Pillow's line joints leave pale specks
    # between short curve segments; dabs give round joins and caps with no gaps.
    if closed:
        pts = pts + pts[:1]
    r = width / 2
    step = max(1.0, r / 4)
    for (x0, y0), (x1, y1) in zip(pts, pts[1:]):
        n = max(1, int(((x1 - x0) ** 2 + (y1 - y0) ** 2) ** 0.5 / step))
        for i in range(n + 1):
            x, y = x0 + (x1 - x0) * i / n, y0 + (y1 - y0) * i / n
            draw.ellipse((x - r, y - r, x + r, y + r), fill=color)


def draw(size: int) -> Image.Image:
    big = size * SS
    s = big / 256.0
    with_wave = size >= 32
    # Matches the SVG transform. Without the wave the folder is centred on its
    # own and drawn a little larger, so small sizes use the whole square.
    k, cy = (1.5, 141) if with_wave else (1.6, 128)

    def place(pts):
        return [(((x - 128) * k + 128) * s, ((y - cy) * k + 128) * s) for x, y in pts]

    img = Image.new("RGBA", (big, big), (0, 0, 0, 0))
    folder = place(_folder_outline())

    # Rim first; the fill then covers its inner half, like paint-order="stroke".
    rim = ImageDraw.Draw(img)
    rim.polygon(folder, fill=RIM)
    _stroke(rim, folder, RIM, RIM_WIDTH * k * s, closed=True)

    ys = [y for _, y in folder]
    fill = _vertical_gradient(big, FOLDER_TOP, FOLDER_BOTTOM, min(ys), max(ys))
    mask = Image.new("L", (big, big), 0)
    ImageDraw.Draw(mask).polygon(folder, fill=255)
    fill.putalpha(mask)
    img.alpha_composite(fill)

    if with_wave:
        d = ImageDraw.Draw(img)
        wave = place(_water_line())
        _stroke(d, wave, RIM, 16 * k * s)
        _stroke(d, wave, WAVE, 10 * k * s)

    return img.resize((size, size), Image.LANCZOS)


if __name__ == "__main__":
    draw(256).save("assets/drift-256.png")
    draw(180).save("assets/drift.png")
    sizes = [16, 24, 32, 48, 64, 128, 256]
    frames = [draw(n) for n in sizes]
    frames[-1].save(
        "assets/drift.ico",
        sizes=[(n, n) for n in sizes],
        append_images=frames[:-1],
    )
    print("icon ok")
