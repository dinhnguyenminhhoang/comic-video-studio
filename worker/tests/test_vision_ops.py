from pathlib import Path

import cv2
import numpy as np

from comic_worker.inpaint import inpaint_page
from comic_worker.panels import split_panels
from comic_worker.text_detect import detect_and_ocr_page


def _make_synthetic_manga_page(path: Path) -> None:
    """Creates a synthetic 2-panel manga page with a white speech bubble containing dark text."""
    canvas = np.full((600, 420, 3), 255, dtype=np.uint8)
    # Top panel (black border + gray fill)
    cv2.rectangle(canvas, (20, 20), (400, 270), (210, 210, 210), -1)
    cv2.rectangle(canvas, (20, 20), (400, 270), (15, 15, 15), 4)
    # Speech bubble inside top panel
    cv2.ellipse(canvas, (150, 140), (75, 45), 0, 0, 360, (255, 255, 255), -1)
    cv2.ellipse(canvas, (150, 140), (75, 45), 0, 0, 360, (10, 10, 10), 2)
    cv2.putText(canvas, "HELLO", (105, 148), cv2.FONT_HERSHEY_SIMPLEX, 0.9, (0, 0, 0), 2)

    # Bottom panel
    cv2.rectangle(canvas, (20, 310), (400, 570), (185, 195, 210), -1)
    cv2.rectangle(canvas, (20, 310), (400, 570), (15, 15, 15), 4)
    cv2.imwrite(str(path), canvas)


def _make_synthetic_webtoon(path: Path) -> None:
    """Creates a tall vertical strip with 2 colored scenes separated by a white gutter."""
    canvas = np.full((1200, 300, 3), 255, dtype=np.uint8)
    # Scene 1: noisy texture
    rng = np.random.default_rng(42)
    canvas[40:440, 10:290] = rng.integers(40, 200, size=(400, 280, 3), dtype=np.uint8)
    # Scene 2: noisy texture after 120px white gutter
    canvas[560:1120, 10:290] = rng.integers(40, 200, size=(560, 280, 3), dtype=np.uint8)
    cv2.imwrite(str(path), canvas)


def test_split_panels_detects_manga_panels(tmp_path: Path) -> None:
    img_path = tmp_path / "manga.png"
    _make_synthetic_manga_page(img_path)

    panels = split_panels(img_path, reading_dir="rtl")
    assert len(panels) == 2
    assert panels[0]["y"] < panels[1]["y"]


def test_split_panels_cuts_webtoon_strips(tmp_path: Path) -> None:
    img_path = tmp_path / "webtoon.png"
    _make_synthetic_webtoon(img_path)

    panels = split_panels(img_path, reading_dir="vertical")
    assert len(panels) >= 2


def test_detect_text_and_inpaint_removes_bubble_text(tmp_path: Path) -> None:
    img_path = tmp_path / "manga.png"
    mask_path = tmp_path / "mask.png"
    clean_path = tmp_path / "clean.png"
    _make_synthetic_manga_page(img_path)

    panels = split_panels(img_path, reading_dir="rtl")
    ocr_res = detect_and_ocr_page(img_path, mask_path, panels=panels, lang="skip")
    assert mask_path.exists()
    assert len(ocr_res["regions"]) >= 1
    assert ocr_res["regions"][0]["panel_idx"] == 0

    inp_res = inpaint_page(img_path, clean_path, auto_mask_path=mask_path)
    assert clean_path.exists()
    assert inp_res["tiles_processed"] >= 1

    # Verify dark text pixels inside the bubble center were cleaned back to bright white
    before = cv2.imread(str(img_path), cv2.IMREAD_GRAYSCALE)
    after = cv2.imread(str(clean_path), cv2.IMREAD_GRAYSCALE)
    roi_before = before[115:165, 95:205]
    roi_after = after[115:165, 95:205]
    assert int(np.count_nonzero(roi_after < 100)) < int(np.count_nonzero(roi_before < 100))


def test_detect_dark_bubble_and_spotless_uniform_inpaint(tmp_path: Path) -> None:
    img_path = tmp_path / "dark_bubble.png"
    mask_path = tmp_path / "mask.png"
    clean_path = tmp_path / "clean.png"

    canvas = np.full((500, 420, 3), 240, dtype=np.uint8)
    cv2.rectangle(canvas, (20, 20), (400, 480), (190, 195, 205), -1)
    # Dark speech bubble with bright white text
    cv2.ellipse(canvas, (210, 240), (110, 60), 0, 0, 360, (18, 18, 22), -1)
    cv2.putText(canvas, "DARK", (145, 252), cv2.FONT_HERSHEY_SIMPLEX, 1.1, (250, 250, 250), 2)
    cv2.imwrite(str(img_path), canvas)

    res = detect_and_ocr_page(img_path, mask_path, panels=[], lang="skip")
    assert len(res["regions"]) >= 1

    inp_res = inpaint_page(img_path, clean_path, auto_mask_path=mask_path)
    assert inp_res["engine"] == "opencv_telea"
    assert inp_res["tiles_processed"] >= 1

    after = cv2.imread(str(clean_path), cv2.IMREAD_GRAYSCALE)
    roi_after = after[215:265, 135:285]
    assert int(np.count_nonzero(roi_after > 140)) == 0
