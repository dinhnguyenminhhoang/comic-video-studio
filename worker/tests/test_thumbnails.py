import hashlib
from pathlib import Path

import pytest
from PIL import Image, ImageDraw

from comic_worker.thumbnails import HEIGHT, MAX_BYTES, WIDTH, _crop, _jpeg, _portrait_crop, compose_thumbnails


def sources(tmp_path: Path) -> list[dict]:
    output = []
    for index, color in enumerate(["#b82735", "#4259ba", "#8b369a"]):
        image = Image.new("RGB", (360, 720), color)
        draw = ImageDraw.Draw(image)
        draw.ellipse((30 + index * 15, 40, 250, 300), fill="#e0b080")
        draw.polygon([(0, 720), (180, 180 + index * 40), (360, 720)], fill="#202536")
        path = tmp_path / f"source-{index}.png"
        image.save(path)
        output.append({"id": str(index), "image_abs_path": str(path), "bbox": None})
    return output


def test_three_distinct_jpeg_layouts_keep_vietnamese_text_in_bounds(tmp_path: Path):
    title = "ĐẠI QUẢN GIA LÀ MA HOÀNG: TRÙNG SINH VÀ BÁO THÙ"
    result = compose_thumbnails({"title": title, "badge": "CHƯƠNG 1–10", "sources": sources(tmp_path), "source_ids": ["2", "0", "1"], "output_dir": str(tmp_path / "out")})
    assert result["source_ids"] == ["2", "0", "1"]
    assert [v["id"] for v in result["variants"]] == ["triptych", "hero", "duel"]
    hashes = set()
    for variant in result["variants"]:
        path = Path(variant["abs_path"])
        assert path.stat().st_size == variant["bytes"] < MAX_BYTES
        with Image.open(path) as image:
            assert image.format == "JPEG" and image.mode == "RGB"
            assert image.size == (WIDTH, HEIGHT)
        hashes.add(hashlib.sha256(path.read_bytes()).hexdigest())
        text = next(box for box in variant["text_boxes"] if box["kind"] == "title")
        assert " ".join(text["text"].split()) == title
        for box in variant["text_boxes"]:
            left, top, right, bottom = box["bounds"]
            assert 0 < left < right < WIDTH
            assert 0 < top < bottom <= 1980  # Room below for YouTube's duration overlay.
    assert len(hashes) == 3
    assert not list((tmp_path / "out").glob("*.tmp"))


def test_auto_selection_ignores_missing_images_and_can_use_one_source(tmp_path: Path):
    candidates = sources(tmp_path)[:1]
    candidates.append({"id": "missing", "image_abs_path": str(tmp_path / "missing.png")})
    result = compose_thumbnails({"title": "NHÂN VẬT CHÍNH", "badge": "", "sources": candidates, "output_dir": str(tmp_path / "out")})
    assert result["source_ids"] == ["0"]
    assert len(result["variants"]) == 3


@pytest.mark.parametrize("selection", [["unknown"], ["0", "0"], ["0", "1", "2", "3"]])
def test_invalid_source_selection_is_rejected(tmp_path: Path, selection: list[str]):
    with pytest.raises(ValueError, match="khung"):
        compose_thumbnails({"title": "Tiêu đề", "sources": sources(tmp_path), "source_ids": selection, "output_dir": str(tmp_path / "out")})


def test_crop_is_clamped_and_outside_boxes_fail():
    image = Image.new("RGB", (100, 100), "red")
    assert _crop(image, {"x": -10, "y": -10, "w": 50, "h": 50}).size == (40, 40)
    with pytest.raises(ValueError, match="ngoài"):
        _crop(image, {"x": 200, "y": 10, "w": 20, "h": 30})


def test_long_webtoon_strip_uses_a_portrait_region_instead_of_the_whole_page():
    image = Image.new("RGB", (200, 3000), "white")
    draw = ImageDraw.Draw(image)
    draw.rectangle((0, 1800, 200, 2090), fill="#9c2538")
    draw.ellipse((45, 1830, 155, 1980), fill="#e9b590")
    cropped = _portrait_crop(image)
    assert cropped.size == (200, 290)
    assert cropped.getpixel((100, 100)) != (255, 255, 255)


def test_jpeg_compression_enforces_file_size_on_detailed_images(tmp_path: Path):
    noise = Image.effect_noise((WIDTH, HEIGHT), 75).convert("RGB")
    path = tmp_path / "noise.jpg"
    assert _jpeg(noise, path) == path.stat().st_size < MAX_BYTES


def test_empty_or_oversized_title_is_rejected(tmp_path: Path):
    for title in ["", " " * 20, "a" * 121]:
        with pytest.raises(ValueError, match="Tiêu đề"):
            compose_thumbnails({"title": title, "output_dir": str(tmp_path)})
