"""Делает гостя: plugin/special/<имя>.rgba для Windows и <имя>.mp4 для mpv.

Чисто белый фон у краёв картинки становится прозрачным, остальные картинки получают скруглённые
углы. Рассыпание на Windows рисует плеер, для mpv оно записывается в ролик.

Запуск: python scripts/guest.py <квадратная картинка> <имя>. Нужны numpy, Pillow и ffmpeg.
"""

import subprocess
import sys
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFilter

SIZE, FPS = 512, 30
STILL, SNAP, EMPTY = 7.0, 3.0, 0.0  # секунды: стоит, рассыпается, пусто
GRAIN = 2  # размер пылинки в пикселях
BACKGROUND = np.array([25, 25, 25], np.float32)  # фон тёмной темы Claude: окно исчезает незаметно
OUTPUT = Path(__file__).resolve().parent.parent / f"plugin/special/{sys.argv[2]}.mp4"

def cut_out(card: Image.Image) -> np.ndarray:
    """RGBA без белого фона, если он есть, иначе карточка со скруглёнными углами."""
    size = 400
    rgb = card.convert("RGB").resize((size, size), Image.LANCZOS)
    pixels = np.asarray(rgb, np.float32)
    alpha = Image.new("L", (size, size), 0)
    ImageDraw.Draw(alpha).rounded_rectangle((0, 0, size - 1, size - 1), 28, fill=255)
    alpha = np.asarray(alpha, np.float32) / 255
    darkest = pixels.min(axis=2)
    corners = [(0, 0), (size - 1, 0)]
    if all(darkest[y, x] > 240 for x, y in corners):
        mask = Image.fromarray(((darkest > 205) * 255).astype(np.uint8)).copy()
        for corner in corners:
            ImageDraw.floodfill(mask, corner, 128)
        # Мех у края полупрозрачный: чем белее точка рядом с фоном, тем она прозрачнее.
        near = Image.fromarray(((np.asarray(mask) == 128) * 255).astype(np.uint8)).filter(ImageFilter.MaxFilter(9))
        soft = ((250 - darkest) / 110).clip(0, 1)
        alpha = np.where(np.asarray(near) > 0, soft, 1)
        pixels = ((pixels - 255 * (1 - alpha[..., None])) / np.maximum(alpha, 0.02)[..., None]).clip(0, 255)
    return np.dstack([pixels, alpha * 255]).round().astype(np.uint8)


random = np.random.default_rng(42)
source = Image.open(sys.argv[1]).convert("RGBA").resize((SIZE, SIZE), Image.LANCZOS)
card = Image.new("RGBA", source.size, "white")
card.alpha_composite(source)
OUTPUT.with_suffix(".rgba").write_bytes(cut_out(card).tobytes())
image = np.asarray(card.convert("RGB"), np.float32)

cells = SIZE // GRAIN
grid_y, grid_x = np.mgrid[0:cells, 0:cells] * GRAIN
colors = image[::GRAIN, ::GRAIN].reshape(-1, 3)
# Плавный шум делает границу распада рваной, а не прямой линией.
noise = Image.fromarray((random.random((cells // 16, cells // 16)) * 255).astype(np.uint8))
noise = np.asarray(noise.resize((cells, cells), Image.BICUBIC).filter(ImageFilter.GaussianBlur(3)), np.float32) / 255
# Волна идёт справа налево и чуть сверху вниз.
order = 0.75 * (1 - grid_x / SIZE) + 0.25 * grid_y / SIZE
start = (0.6 * order + 0.3 * noise + 0.05 * random.random((cells, cells))).clip(0, 0.65)
life = 0.2 + 0.15 * random.random((cells, cells))
angle = random.normal(-0.75, 0.45, (cells, cells))  # вверх и вправо
speed = 60 + 130 * random.random((cells, cells))
phase = random.random((cells, cells)) * 6.28


def snapped(progress: float) -> np.ndarray:
    age = ((progress - start) / life).clip(0, 1)
    whole = np.kron(age == 0, np.ones((GRAIN, GRAIN), bool))[..., None]
    frame = np.where(whole, image, BACKGROUND)
    flying = ((age > 0) & (age < 1)).ravel()
    a = age.ravel()[flying]
    distance = speed.ravel()[flying] * a**1.5
    x = grid_x.ravel()[flying] + np.cos(angle.ravel()[flying]) * distance + 5 * a * np.sin(phase.ravel()[flying] + 6 * a)
    y = grid_y.ravel()[flying] + np.sin(angle.ravel()[flying]) * distance
    alpha = ((1 - a) ** 1.2)[:, None]
    # Пыль темнеет и буреет, иначе белый фон карточки слепит.
    dust = colors[flying] * (1 - 0.45 * a[:, None]) * np.array([1, 0.94, 0.86])
    for dy in range(GRAIN):
        for dx in range(GRAIN):
            px, py = (x + dx).astype(int), (y + dy).astype(int)
            ok = (px >= 0) & (px < SIZE) & (py >= 0) & (py < SIZE)
            frame[py[ok], px[ok]] = frame[py[ok], px[ok]] * (1 - alpha[ok]) + dust[ok] * alpha[ok]
    return frame


encoder = subprocess.Popen(
    ["ffmpeg", "-v", "error", "-y", "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", f"{SIZE}x{SIZE}", "-r", str(FPS), "-i", "-",
     "-c:v", "libx264", "-pix_fmt", "yuv420p", "-crf", "20", "-preset", "slow", "-movflags", "+faststart", str(OUTPUT)],
    stdin=subprocess.PIPE,
)
for i in range(round((STILL + SNAP + EMPTY) * FPS)):
    progress = (i / FPS - STILL) / SNAP
    frame = image if progress <= 0 else snapped(min(progress, 1.01))
    encoder.stdin.write(frame.clip(0, 255).astype(np.uint8).tobytes())
encoder.stdin.close()
sys.exit(encoder.wait())
