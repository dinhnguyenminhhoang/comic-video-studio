"""Local comic thumbnail composition. No generated characters or external image services."""
from __future__ import annotations

import io
import os
from functools import lru_cache
from pathlib import Path
from typing import Any

from PIL import Image, ImageDraw, ImageEnhance, ImageFont, ImageOps, ImageStat

WIDTH, HEIGHT = 3840, 2160
MAX_BYTES = 2_000_000  # Conservative export target, below YouTube's current desktop/API limit.
LAYOUTS = [("triptych", "Ba khung chéo"), ("hero", "Nhân vật nổi bật"), ("duel", "Hai phía đối đầu")]


def _font(size: int) -> ImageFont.FreeTypeFont:
    fonts = Path(os.environ.get("WINDIR", "C:/Windows")) / "Fonts"
    for path in [fonts / "arialbd.ttf", fonts / "tahomabd.ttf",
                 Path("/usr/share/fonts/truetype/dejavu/DejaVuSansCondensed-Bold.ttf"),
                 Path("/System/Library/Fonts/Supplemental/Arial Bold.ttf")]:
        if path.is_file():
            return ImageFont.truetype(str(path), size)
    raise ValueError("Không tìm thấy font TrueType hỗ trợ tiếng Việt (Arial Bold / DejaVu Sans).")


def _crop(image: Image.Image, bbox: dict[str, int] | None) -> Image.Image:
    if not bbox:
        return image.copy()
    x, y = max(0, bbox["x"]), max(0, bbox["y"])
    right, bottom = min(image.width, bbox["x"] + bbox["w"]), min(image.height, bbox["y"] + bbox["h"])
    if right <= x or bottom <= y:
        raise ValueError("Khung ảnh nằm ngoài trang truyện.")
    return image.crop((x, y, right, bottom))


def _score(image: Image.Image) -> tuple[float, bytes]:
    small = ImageOps.fit(image, (96, 96), centering=(0.5, 0.3))
    stats = ImageStat.Stat(small)
    saturation = ImageStat.Stat(small.convert("HSV")).mean[1]
    gray = small.convert("L")
    white = sum(count for level, count in enumerate(gray.histogram()) if level >= 242) / (96 * 96)
    black = sum(gray.histogram()[:28]) / (96 * 96)
    pixels = small.tobytes()
    skin = sum(r > g * 1.08 and r > b * 1.12 and g > 65 and b > 40 for r, g, b in zip(pixels[0::3], pixels[1::3], pixels[2::3])) / (96 * 96)
    aspect = min(image.width / max(1, image.height), image.height / max(1, image.width))
    score = sum(stats.stddev) / 3 + saturation * 0.25 + aspect * 25 + skin * 70 - white * 85 - black * 65
    fingerprint = bytes(value // 32 for value in gray.resize((8, 8)).tobytes())
    return score, fingerprint


def _portrait_crop(image: Image.Image) -> Image.Image:
    """Find a colorful portrait-sized region instead of squeezing an entire webtoon strip."""
    if image.height <= image.width * 2.2:
        return image
    height = min(image.height, round(image.width * 1.45))
    step = max(1, image.width // 3)
    positions = list(range(0, image.height - height + 1, step)) + [image.height - height]
    position = max(positions, key=lambda y: _score(image.crop((0, y, image.width, y + height)))[0])
    return image.crop((0, position, image.width, position + height))


def _select(sources: list[dict[str, Any]], explicit: list[str], load: Any) -> list[dict[str, Any]]:
    if explicit:
        by_id = {source["id"]: source for source in sources}
        if len(explicit) > 3 or len(set(explicit)) != len(explicit) or any(key not in by_id for key in explicit):
            raise ValueError("Chọn từ 1 đến 3 khung khác nhau thuộc chương này.")
        selected = [by_id[key] for key in explicit]
        for source in selected:
            load(source)
        return selected
    ranked = []
    for source in sources:
        try:
            score, fingerprint = _score(load(source))
            ranked.append((score, fingerprint, source))
        except (OSError, ValueError):
            continue
    ranked.sort(key=lambda item: item[0], reverse=True)
    selected, fingerprints = [], []
    for _, fingerprint, source in ranked:
        if any(sum(a != b for a, b in zip(fingerprint, previous)) < 7 for previous in fingerprints):
            continue
        selected.append(source)
        fingerprints.append(fingerprint)
        if len(selected) == 3:
            break
    if not selected and ranked:
        selected = [ranked[0][2]]
    if not selected:
        raise ValueError("Không có ảnh truyện hợp lệ để tạo thumbnail.")
    return selected


def _panel(canvas: Image.Image, image: Image.Image, points: list[tuple[int, int]], color: str) -> None:
    left, top = min(x for x, _ in points), min(y for _, y in points)
    right, bottom = max(x for x, _ in points), max(y for _, y in points)
    crop = ImageOps.fit(image, (right - left, bottom - top), Image.Resampling.LANCZOS, centering=(0.5, 0.28))
    crop = ImageEnhance.Color(crop).enhance(1.16)
    crop = ImageEnhance.Contrast(crop).enhance(1.10)
    mask = Image.new("L", canvas.size)
    ImageDraw.Draw(mask).polygon(points, fill=255)
    layer = Image.new("RGB", canvas.size)
    layer.paste(crop, (left, top))
    canvas.paste(layer, mask=mask)
    ImageDraw.Draw(canvas).line(points + [points[0]], fill=color, width=5)


def _artwork(images: list[Image.Image], layout: str) -> Image.Image:
    # Compose imagery at 720p, then draw typography at full 4K resolution.
    a, b, c = [images[index % len(images)] for index in range(3)]
    canvas = Image.new("RGB", (1280, 720), "#100a18")
    if layout == "triptych":
        _panel(canvas, b, [(0, 0), (428, 0), (344, 720), (0, 720)], "#bb53ff")
        _panel(canvas, c, [(875, 0), (1280, 0), (1280, 720), (776, 720)], "#ff4668")
        _panel(canvas, a, [(438, 0), (864, 0), (766, 720), (354, 720)], "#f54c69")
    elif layout == "hero":
        _panel(canvas, b, [(0, 0), (462, 0), (374, 390), (0, 390)], "#ad66ff")
        _panel(canvas, c, [(0, 400), (370, 400), (302, 720), (0, 720)], "#ff7845")
        _panel(canvas, a, [(474, 0), (1280, 0), (1280, 720), (314, 720)], "#ffbd49")
    else:
        _panel(canvas, a, [(0, 0), (712, 0), (560, 720), (0, 720)], "#c255ff")
        _panel(canvas, c, [(724, 0), (1280, 0), (1280, 720), (572, 720)], "#ff394f")
    return canvas.resize((WIDTH, HEIGHT), Image.Resampling.LANCZOS)


def _fit_text(text: str, max_width: int, max_height: int, max_lines: int, max_size: int) -> tuple[str, ImageFont.FreeTypeFont, tuple[int, int, int, int]]:
    draw = ImageDraw.Draw(Image.new("RGB", (1, 1)))
    for size in range(max_size, 35, -4):
        font, lines = _font(size), [""]
        for word in text.split():
            candidate = (lines[-1] + " " + word).strip()
            if draw.textbbox((0, 0), candidate, font=font, stroke_width=10)[2] <= max_width:
                lines[-1] = candidate
            else:
                lines.append(word)
        rendered = "\n".join(line for line in lines if line)
        bounds = draw.multiline_textbbox((0, 0), rendered, font=font, spacing=12, align="center", stroke_width=10)
        if len(lines) <= max_lines and bounds[2] - bounds[0] <= max_width and bounds[3] - bounds[1] <= max_height:
            return rendered, font, bounds
    raise ValueError("Tiêu đề quá dài để đặt rõ ràng trên thumbnail; hãy rút ngắn nội dung.")


def _lettering(canvas: Image.Image, title: str, badge: str, layout: str) -> tuple[Image.Image, list[dict[str, Any]]]:
    overlay = Image.new("RGBA", canvas.size)
    draw = ImageDraw.Draw(overlay)
    for y in range(HEIGHT // 2, HEIGHT):
        alpha = round(225 * ((y - HEIGHT // 2) / (HEIGHT // 2)) ** 0.7)
        draw.line((0, y, WIDTH, y), fill=(5, 4, 12, alpha))
    canvas = Image.alpha_composite(canvas.convert("RGBA"), overlay)
    draw = ImageDraw.Draw(canvas)
    boxes = []
    # Keep all lettering away from the bottom-right YouTube duration overlay.
    for kind, text, top, max_height, size, fill in [
        ("badge", badge.upper(), 1430, 160, 132, "#ffffff"),
        ("title", title.upper(), 1640, 340, 184, "#ffe847" if layout != "hero" else "#ffffff"),
    ]:
        if not text:
            continue
        rendered, font, bounds = _fit_text(text, 3400, max_height, 2 if kind == "title" else 1, size)
        width, height = bounds[2] - bounds[0], bounds[3] - bounds[1]
        x, y = (WIDTH - width) // 2 - bounds[0], top - bounds[1]
        draw.multiline_text((x + 8, y + 12), rendered, font=font, fill="#000000", spacing=12, align="center", stroke_width=14, stroke_fill="#000000")
        draw.multiline_text((x, y), rendered, font=font, fill=fill, spacing=12, align="center", stroke_width=10, stroke_fill="#09070b")
        boxes.append({"kind": kind, "text": rendered, "bounds": [x + bounds[0], y + bounds[1], x + bounds[2], y + bounds[3]]})
    return canvas.convert("RGB"), boxes


def _jpeg(image: Image.Image, target: Path) -> int:
    for quality in [94, 90, 86, 82, 76, 68, 58, 46, 32, 20]:
        buffer = io.BytesIO()
        image.save(buffer, format="JPEG", quality=quality, optimize=True, progressive=True, subsampling=0 if quality >= 86 else 2)
        data = buffer.getvalue()
        if len(data) < MAX_BYTES:
            temporary = target.with_suffix(".jpg.tmp")
            temporary.write_bytes(data)
            temporary.replace(target)
            return len(data)
    raise ValueError("Không nén được thumbnail dưới giới hạn dung lượng xuất.")


def compose_thumbnails(params: dict[str, Any]) -> dict[str, Any]:
    title = " ".join(str(params.get("title", "")).split())
    badge = " ".join(str(params.get("badge", "")).split())
    if not title or len(title) > 120 or len(badge) > 45:
        raise ValueError("Tiêu đề cần từ 1–120 ký tự; dòng phụ tối đa 45 ký tự.")
    sources = params.get("sources") or []
    output = Path(params["output_dir"])
    output.mkdir(parents=True, exist_ok=True)

    @lru_cache(maxsize=2)
    def page(path: str) -> Image.Image:
        with Image.open(path) as opened:
            return ImageOps.exif_transpose(opened).convert("RGB")

    def load(source: dict[str, Any]) -> Image.Image:
        return _portrait_crop(_crop(page(source["image_abs_path"]), source.get("bbox")))

    selected = _select(sources, params.get("source_ids") or [], load)
    images = [load(source) for source in selected]
    variants = []
    for layout, label in LAYOUTS:
        image, text_boxes = _lettering(_artwork(images, layout), title, badge, layout)
        path = output / f"thumbnail_{layout}.jpg"
        size = _jpeg(image, path)
        variants.append({"id": layout, "label": label, "abs_path": str(path.resolve()),
                         "width": WIDTH, "height": HEIGHT, "bytes": size, "text_boxes": text_boxes})
    page.cache_clear()
    return {"source_ids": [source["id"] for source in selected], "variants": variants}
