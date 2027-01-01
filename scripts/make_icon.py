#!/usr/bin/env python3
"""Generate VeloDrop app icons (macOS .icns, Windows .ico, PNG previews).

Design adapted from the VeloPad icon pipeline (squircle base, diagonal
cyan -> sapphire -> indigo gradient, glass rim, corner badge), redrawn for
file transfer: a paper sheet with two-way transfer arrows and a paper-plane
badge in the bottom-right obsidian circle.

Usage:
    python3 scripts/make_icon.py [icns_out] [preview256_out] [embedded128_out] [ico_out] [png512_out]
Requires: Pillow
"""
import io
import os
import struct
import sys

from PIL import Image, ImageDraw, ImageFilter


def lerp_color(c1, c2, t):
    t = max(0.0, min(1.0, t))
    return (
        int(c1[0] + (c2[0] - c1[0]) * t),
        int(c1[1] + (c2[1] - c1[1]) * t),
        int(c1[2] + (c2[2] - c1[2]) * t),
        255,
    )


def draw_arrow(draw, x_from, x_to, y, thickness, color, head_len=0.090):
    """Rounded horizontal arrow from tail x_from to tip x_to at center-height y."""
    direction = 1 if x_to >= x_from else -1
    head = int(head_len * 2048) if head_len < 1 else int(head_len)
    # shaft spans from the tail to just inside the head base
    shaft_near_head = x_to - direction * int(head * 0.55)
    shaft_x0, shaft_x1 = sorted((x_from, shaft_near_head))
    draw.rounded_rectangle(
        [shaft_x0, y - thickness // 2, shaft_x1, y + thickness // 2],
        radius=thickness // 2,
        fill=color,
    )
    # triangular head at the tip
    head_h = int(thickness * 2.4)
    base_x = x_to - direction * head
    draw.polygon(
        [
            (x_to, y),
            (base_x, y - head_h // 2),
            (base_x, y + head_h // 2),
        ],
        fill=color,
    )


def make_master_1024() -> Image.Image:
    # Supersampled 2048x2048 canvas for razor-sharp curves and shadows
    s = 2048
    img = Image.new("RGBA", (s, s), (0, 0, 0, 0))

    # 1. macOS squircle base with signature electric-cyan -> sapphire -> indigo gradient
    pad = int(s * 0.095)
    radius = int(s * 0.228)
    mask = Image.new("L", (s, s), 0)
    ImageDraw.Draw(mask).rounded_rectangle([pad, pad, s - pad, s - pad], radius=radius, fill=255)

    sh_mask = mask.filter(ImageFilter.GaussianBlur(radius=int(s * 0.022)))
    shadow = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    shadow.paste((0, 0, 0, 88), (0, int(s * 0.016)), sh_mask)
    img = Image.alpha_composite(img, shadow)

    grad = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    gpx = grad.load()
    c_tl = (56, 189, 248)   # electric sky cyan
    c_mid = (37, 99, 235)   # royal sapphire blue
    c_br = (22, 27, 74)     # deep midnight indigo
    span = float((s - 2 * pad) * 1.45)
    for y in range(pad, s - pad):
        dy = y - pad
        for x in range(pad, s - pad):
            t = (dy * 0.85 + (x - pad) * 0.60) / span
            if t < 0.50:
                gpx[x, y] = lerp_color(c_tl, c_mid, t / 0.50)
            else:
                gpx[x, y] = lerp_color(c_mid, c_br, (t - 0.50) / 0.50)

    bg = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    bg.paste(grad, (0, 0), mask)
    img = Image.alpha_composite(img, bg)

    # Subtle radial top specular glow
    glow = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    gd = ImageDraw.Draw(glow)
    gd.ellipse([int(s * 0.14), int(s * 0.03), int(s * 0.86), int(s * 0.54)], fill=(186, 235, 255, 50))
    glow = glow.filter(ImageFilter.GaussianBlur(radius=95))
    glow_clipped = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    glow_clipped.paste(glow, (0, 0), mask)
    img = Image.alpha_composite(img, glow_clipped)

    # Crisp glass inner rim
    draw = ImageDraw.Draw(img)
    draw.rounded_rectangle(
        [pad, pad, s - pad, s - pad],
        radius=radius,
        outline=(200, 235, 255, 92),
        width=int(s * 0.006),
    )

    # 2. Layered paper sheets: frosted back sheet + bright front sheet with dog-ear fold
    bl, bt, br, bb = int(s * 0.27), int(s * 0.17), int(s * 0.79), int(s * 0.76)
    back = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    ImageDraw.Draw(back).rounded_rectangle(
        [bl, bt, br, bb], radius=int(s * 0.055), fill=(210, 232, 255, 115)
    )
    img = Image.alpha_composite(img, back)

    fl, ft, fr, fb = int(s * 0.20), int(s * 0.22), int(s * 0.73), int(s * 0.82)
    fold = int(s * 0.125)

    paper_mask = Image.new("L", (s, s), 0)
    pm = ImageDraw.Draw(paper_mask)
    pm.rounded_rectangle([fl, ft, fr, fb], radius=int(s * 0.05), fill=255)
    pm.polygon([(fr - fold, ft - 2), (fr + 2, ft - 2), (fr + 2, ft + fold)], fill=0)

    psh = paper_mask.filter(ImageFilter.GaussianBlur(radius=30))
    sh_layer = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    sh_layer.paste((10, 18, 48, 130), (0, 22), psh)
    img = Image.alpha_composite(img, sh_layer)

    paper = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    paper.paste((248, 251, 255, 255), (0, 0), paper_mask)
    img = Image.alpha_composite(img, paper)

    draw = ImageDraw.Draw(img)
    draw.polygon(
        [(fr - fold, ft), (fr - fold, ft + fold), (fr, ft + fold)],
        fill=(198, 218, 242, 255),
    )
    draw.line([(fr - fold, ft), (fr - fold, ft + fold), (fr, ft + fold)], fill=(158, 186, 222, 255), width=4)

    # Vertical gutter rail (as in the reference pipeline)
    margin_x = fl + int(s * 0.088)
    draw.line([(margin_x, ft + int(s * 0.04)), (margin_x, fb - int(s * 0.04))], fill=(56, 152, 242, 105), width=5)

    # Two-way transfer arrows on the sheet:
    #   send (right, sapphire) on top, receive (left, cyan) below, plus speed dashes.
    arrow_thick = int(s * 0.043)
    dot_r = int(s * 0.026)
    track_l = margin_x + int(s * 0.085)
    track_r = fr - int(s * 0.10)

    # speed dashes left of the arrows
    dash_y = [0.300, 0.420, 0.500]
    dash_cols = [(124, 58, 237), (234, 118, 48), (16, 168, 132)]
    for frac, col in zip(dash_y, dash_cols):
        y = int(s * frac)
        draw.rounded_rectangle(
            [track_l, y - dot_r // 2, track_l + int(s * 0.055), y + dot_r // 2],
            radius=dot_r // 2,
            fill=col + (255,),
        )

    # outgoing arrow (left -> right, sapphire blue)
    y_send = int(s * 0.360)
    draw_arrow(draw, track_l + int(s * 0.085), track_r, y_send, arrow_thick, (37, 99, 235, 255))
    # incoming arrow (right -> left, electric cyan)
    y_recv = int(s * 0.485)
    draw_arrow(draw, track_r, track_l + int(s * 0.085), y_recv, arrow_thick, (6, 162, 198, 255))

    # small endpoint dots anchoring the exchange loop
    for (cx, cy, col) in [
        (track_l + int(s * 0.085), y_send, (37, 99, 235, 255)),
        (track_r, y_recv, (6, 162, 198, 255)),
    ]:
        draw.ellipse([cx - dot_r, cy - dot_r, cx + dot_r, cy + dot_r], fill=col)

    # 3. Obsidian badge with paper-plane emblem (bottom-right, VeloPad-style badge)
    bx, by = int(s * 0.725), int(s * 0.725)
    br_badge = int(s * 0.180)

    bsh = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    ImageDraw.Draw(bsh).ellipse(
        [bx - br_badge, by - br_badge + 18, bx + br_badge, by + br_badge + 18],
        fill=(8, 14, 36, 165),
    )
    bsh = bsh.filter(ImageFilter.GaussianBlur(radius=26))
    img = Image.alpha_composite(img, bsh)

    draw = ImageDraw.Draw(img)
    draw.ellipse(
        [bx - br_badge, by - br_badge, bx + br_badge, by + br_badge],
        fill=(15, 23, 42, 255),
        outline=(248, 251, 255, 255),
        width=18,
    )
    draw.ellipse(
        [bx - br_badge + 20, by - br_badge + 20, bx + br_badge - 20, by + br_badge - 20],
        outline=(56, 189, 248, 210),
        width=8,
    )

    # Paper plane: white upper wing + electric-cyan lower wing (two-tone, like the
    # reference's two-tone "V" — white left stroke, cyan right stroke).
    nose_x, nose_y = bx + int(s * 0.095), by - int(s * 0.090)
    tail_top_x, tail_top_y = bx - int(s * 0.095), by - int(s * 0.010)
    notch_x, notch_y = bx - int(s * 0.010), by + int(s * 0.045)
    tail_bot_x, tail_bot_y = bx - int(s * 0.030), by + int(s * 0.095)
    # upper wing (white)
    draw.polygon(
        [(nose_x, nose_y), (tail_top_x, tail_top_y), (notch_x, notch_y)],
        fill=(255, 255, 255, 255),
    )
    # lower wing (cyan)
    draw.polygon(
        [(nose_x, nose_y), (notch_x, notch_y), (tail_bot_x, tail_bot_y)],
        fill=(56, 212, 255, 255),
    )
    # speed accent dash above the tail
    draw.rounded_rectangle(
        [tail_top_x - int(s * 0.030), tail_top_y - int(s * 0.020),
         tail_top_x + int(s * 0.010), tail_top_y - int(s * 0.004)],
        radius=8,
        fill=(147, 235, 255, 240),
    )

    return img.resize((1024, 1024), Image.Resampling.LANCZOS)


def save_png(master: Image.Image, path: str, size: int) -> None:
    if not path:
        return
    os.makedirs(os.path.dirname(path) or ".", exist_ok=True)
    master.resize((size, size), Image.Resampling.LANCZOS).save(path, format="PNG")
    print(f"Generated {path}")


def build_icns(master: Image.Image, output_path: str) -> None:
    specs = [
        (b"icp4", 16), (b"icp5", 32), (b"icp6", 64), (b"ic07", 128),
        (b"ic08", 256), (b"ic09", 512), (b"ic10", 1024),
        (b"ic11", 32), (b"ic12", 64), (b"ic13", 256), (b"ic14", 512),
    ]
    chunks = bytearray()
    for ostype, size in specs:
        resized = master.resize((size, size), Image.Resampling.LANCZOS)
        buf = io.BytesIO()
        resized.save(buf, format="PNG")
        data = buf.getvalue()
        chunks.extend(ostype)
        chunks.extend(struct.pack(">I", len(data) + 8))
        chunks.extend(data)
    total_len = len(chunks) + 8
    os.makedirs(os.path.dirname(output_path) or ".", exist_ok=True)
    tmp_path = output_path + ".tmp"
    with open(tmp_path, "wb") as f:
        f.write(b"icns")
        f.write(struct.pack(">I", total_len))
        f.write(chunks)
    os.replace(tmp_path, output_path)
    print(f"Generated {output_path}")


def build_ico(master: Image.Image, output_path: str) -> None:
    if not output_path:
        return
    os.makedirs(os.path.dirname(output_path) or ".", exist_ok=True)
    master.save(
        output_path,
        format="ICO",
        sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)],
    )
    print(f"Generated {output_path}")


if __name__ == "__main__":
    args = sys.argv[1:]
    out_icns = args[0] if len(args) > 0 else "apps/macos/AppIcon.icns"
    out_prev = args[1] if len(args) > 1 else "apps/macos/icon_preview.png"
    out_emb = args[2] if len(args) > 2 else "apps/macos/app_icon_128.png"
    out_ico = args[3] if len(args) > 3 else "apps/windows/velodrop-gui.ico"
    out_png = args[4] if len(args) > 4 else "apps/linux/velodrop-gui.png"

    master = make_master_1024()
    build_icns(master, out_icns)
    save_png(master, out_prev, 256)
    save_png(master, out_emb, 128)
    build_ico(master, out_ico)
    save_png(master, out_png, 512)
