//! Focused local-only publishing and thumbnail defaults for Đại quản gia làm ma hoàng.
use pipeline_core::Workspace;
use pipeline_core::db::{SqlitePool, create_series, upsert_chapter};
use pipeline_core::models::{ChapterMetadataSuggestion, ReadingDirection};
use pipeline_core::thumbnails::{ThumbnailSet, ThumbnailVariant, get_chapter_thumbnails};
use pipeline_core::timeline::chapter_render_dir;
use pipeline_core::youtube::{
    Privacy, fit_metadata, load_publish_document, save_publish_document, tags_length,
};
use std::future::Future;
use std::path::PathBuf;
use std::time::Duration;

const DEADLINE: Duration = Duration::from_secs(15);
const SERIES: &str = "Đại quản gia làm ma hoàng";
const THUMBNAIL_TITLE: &str = "ĐẠI QUẢN GIA LÀ MA HOÀNG: TRÙNG SINH VÀ BÁO THÙ";

async fn bounded<T>(future: impl Future<Output = T>) -> T {
    tokio::time::timeout(DEADLINE, future)
        .await
        .expect("local story operation timed out")
}

struct TempWorkspace(PathBuf);

impl Drop for TempWorkspace {
    fn drop(&mut self) {
        let parent = std::env::temp_dir();
        assert!(self.0.is_absolute());
        assert_eq!(self.0.parent(), Some(parent.as_path()));
        assert!(
            self.0
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("dai-quan-gia-story-test-")
        );
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            match std::fs::remove_dir_all(&self.0) {
                Ok(()) => return,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
                Err(error) if std::time::Instant::now() >= deadline => {
                    eprintln!(
                        "Temporary story workspace cleanup failed ({}): {error}",
                        self.0.display()
                    );
                    return;
                }
                Err(_) => std::thread::sleep(Duration::from_millis(100)),
            }
        }
    }
}

struct Fixture {
    _temp: TempWorkspace,
    pool: SqlitePool,
    ws: Workspace,
    chapter: String,
    render: PathBuf,
}

impl Fixture {
    async fn new(series_name: &str, chapter_number: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("dai-quan-gia-story-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let temp = TempWorkspace(root.clone());
        let ws = Workspace::new(root);
        ws.ensure_initialized().unwrap();
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .acquire_timeout(Duration::from_secs(5))
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::migrate!("../../migrations").run(&pool).await.unwrap();
        let series = create_series(&pool, series_name, "auto", ReadingDirection::Ltr, "")
            .await
            .unwrap();
        let chapter = upsert_chapter(&pool, &series.id, chapter_number, "")
            .await
            .unwrap();
        sqlx::query("UPDATE chapters SET summary = ? WHERE id = ?")
            .bind("Tóm tắt tiếng Việt: Đại quản gia trở lại để báo thù.")
            .bind(&chapter.id)
            .execute(&pool)
            .await
            .unwrap();
        let render = chapter_render_dir(&pool, &ws, &chapter.id).await.unwrap();

        let source = image::RgbImage::from_pixel(360, 600, image::Rgb([30, 120, 180]));
        source.save(ws.root().join("source.png")).unwrap();
        sqlx::query(
            "INSERT INTO pages (id, chapter_id, idx, file, hash, width, height) VALUES ('page', ?, 0, 'source.png', 'hash', 360, 600)",
        )
        .bind(&chapter.id)
        .execute(&pool)
        .await
        .unwrap();
        for (index, panel) in ["panel-a", "panel-b"].iter().enumerate() {
            sqlx::query(
                "INSERT INTO panels (id, page_id, idx, bbox_json) VALUES (?, 'page', ?, ?)",
            )
            .bind(panel)
            .bind(index as i64)
            .bind(format!(
                "{{\"x\":0,\"y\":{},\"w\":360,\"h\":300}}",
                index * 300
            ))
            .execute(&pool)
            .await
            .unwrap();
        }

        Self {
            _temp: temp,
            pool,
            ws,
            chapter: chapter.id,
            render,
        }
    }

    async fn close(self) {
        bounded(self.pool.close()).await;
    }

    fn write_thumbnail_set(&self, title: &str, badge: &str, source_ids: &[&str]) {
        let output_dir = self.render.join("thumbnails");
        let version = uuid::Uuid::new_v4().to_string();
        let version_dir = output_dir.join(&version);
        std::fs::create_dir_all(&version_dir).unwrap();
        let jpeg = image::RgbImage::from_pixel(3840, 2160, image::Rgb([80, 110, 140]));
        let jpeg_path = self._temp.0.join("thumbnail-source.jpg");
        jpeg.save(&jpeg_path).unwrap();
        let bytes = std::fs::metadata(&jpeg_path).unwrap().len();
        let mut variants = Vec::new();
        for id in ["triptych", "hero", "duel"] {
            let path = version_dir.join(format!("thumbnail_{id}.jpg"));
            std::fs::copy(&jpeg_path, &path).unwrap();
            variants.push(ThumbnailVariant {
                id: id.into(),
                label: id.into(),
                abs_path: path.display().to_string(),
                width: 3840,
                height: 2160,
                bytes,
            });
        }
        let set = ThumbnailSet {
            title: title.into(),
            badge: badge.into(),
            source_ids: source_ids.iter().map(|id| (*id).into()).collect(),
            variants,
            selected_variant: "hero".into(),
            primary_abs_path: self.render.join("thumbnail.jpg").display().to_string(),
        };
        std::fs::write(
            output_dir.join("manifest.json"),
            serde_json::to_vec_pretty(&set).unwrap(),
        )
        .unwrap();
    }
}

#[tokio::test]
async fn chapter_12_uses_the_story_default_publish_metadata() {
    let fixture = bounded(Fixture::new(SERIES, "12")).await;
    let path = fixture.render.join("publish.json");
    let document = bounded(load_publish_document(
        &fixture.pool,
        &fixture.ws,
        &fixture.chapter,
    ))
    .await
    .unwrap();

    assert_eq!(document.title, "Đại quản gia làm ma hoàng - Chương 12");
    assert_eq!(
        document.description,
        "Tóm tắt tiếng Việt: Đại quản gia trở lại để báo thù."
    );
    assert_eq!(document.tags, [SERIES]);
    assert_eq!(document.privacy, Privacy::Private);
    assert_eq!(document.made_for_kids, None);
    assert!(document.contains_synthetic_media);
    assert!(
        !path.exists(),
        "loading defaults must not write publish.json"
    );
    fixture.close().await;
}

#[tokio::test]
async fn decimal_chapter_number_is_preserved_in_the_default_title() {
    let fixture = bounded(Fixture::new(SERIES, "12.5")).await;
    let document = bounded(load_publish_document(
        &fixture.pool,
        &fixture.ws,
        &fixture.chapter,
    ))
    .await
    .unwrap();

    assert!(document.title.contains("Chương 12.5"), "{}", document.title);
    fixture.close().await;
}

#[test]
fn fit_metadata_limits_titles_by_characters_and_removes_angle_brackets() {
    let original = format!("{}<{}>", "Đ".repeat(60), "á".repeat(60));
    let fitted = fit_metadata(ChapterMetadataSuggestion {
        title: original,
        description: String::new(),
        tags: Vec::new(),
    });
    assert_eq!(fitted.title.chars().count(), 100);
    assert_eq!(
        fitted.title,
        format!("{}{}", "Đ".repeat(60), "á".repeat(40))
    );
    assert!(!fitted.title.contains(['<', '>']));

    let uppercase = fit_metadata(ChapterMetadataSuggestion {
        title: THUMBNAIL_TITLE.into(),
        description: String::new(),
        tags: Vec::new(),
    });
    assert_eq!(uppercase.title, THUMBNAIL_TITLE);
}

#[test]
fn fit_metadata_truncates_vietnamese_description_at_a_utf8_boundary() {
    let original = "ế".repeat(1670);
    assert!(original.len() > 5000);
    let fitted = fit_metadata(ChapterMetadataSuggestion {
        title: String::new(),
        description: original.clone(),
        tags: Vec::new(),
    });
    assert!(fitted.description.len() <= 5000);
    assert!(
        fitted
            .description
            .is_char_boundary(fitted.description.len())
    );
    assert!(original.starts_with(&fitted.description));
    assert_eq!(
        fitted.description.as_bytes(),
        &original.as_bytes()[..fitted.description.len()]
    );
    assert_eq!(fitted.description.len(), 4998);
}

#[test]
fn fit_metadata_normalizes_deduplicates_and_caps_tags() {
    let vietnamese = "Đại quản gia làm ma hoàng";
    let fitted = fit_metadata(ChapterMetadataSuggestion {
        title: String::new(),
        description: String::new(),
        tags: vec![
            format!("#{vietnamese}"),
            vietnamese.into(),
            "one,two".into(),
            "  ".into(),
            "x".into(),
            "x".into(),
        ],
    });
    assert_eq!(fitted.tags, [vietnamese, "one two", "x"]);
    let expected_length = vietnamese.chars().count() + 2 + 1 + 7 + 2 + 1 + 1;
    assert_eq!(tags_length(&fitted.tags), expected_length);

    let capped = fit_metadata(ChapterMetadataSuggestion {
        title: String::new(),
        description: String::new(),
        tags: vec!["界".repeat(496), "x y".into(), "a".into(), "b".into()],
    });
    assert_eq!(capped.tags, ["界".repeat(496), "a".into(), "b".into()]);
    assert_eq!(tags_length(&capped.tags), 500);
    assert!(tags_length(&capped.tags) <= 500);
}

#[tokio::test]
async fn default_metadata_round_trips_and_saved_titles_are_validated() {
    let fixture = bounded(Fixture::new(SERIES, "12")).await;
    let defaults = bounded(load_publish_document(
        &fixture.pool,
        &fixture.ws,
        &fixture.chapter,
    ))
    .await
    .unwrap();
    let path = fixture.render.join("publish.json");
    bounded(save_publish_document(
        &fixture.pool,
        &fixture.ws,
        &fixture.chapter,
        &defaults,
    ))
    .await
    .unwrap();
    assert!(path.is_file());
    let loaded = bounded(load_publish_document(
        &fixture.pool,
        &fixture.ws,
        &fixture.chapter,
    ))
    .await
    .unwrap();
    assert_eq!(loaded.title, defaults.title);
    assert_eq!(loaded.description, defaults.description);
    assert_eq!(loaded.tags, defaults.tags);

    let mut uppercase = defaults.clone();
    uppercase.title = THUMBNAIL_TITLE.into();
    bounded(save_publish_document(
        &fixture.pool,
        &fixture.ws,
        &fixture.chapter,
        &uppercase,
    ))
    .await
    .unwrap();
    assert_eq!(
        bounded(load_publish_document(
            &fixture.pool,
            &fixture.ws,
            &fixture.chapter,
        ))
        .await
        .unwrap()
        .title,
        THUMBNAIL_TITLE
    );

    let mut invalid = uppercase;
    invalid.title.push('<');
    assert!(
        bounded(save_publish_document(
            &fixture.pool,
            &fixture.ws,
            &fixture.chapter,
            &invalid,
        ))
        .await
        .is_err()
    );
    fixture.close().await;
}

#[tokio::test]
async fn corrupt_publish_json_is_reported_and_preserved() {
    let fixture = bounded(Fixture::new(SERIES, "12")).await;
    let path = fixture.render.join("publish.json");
    let bytes = b"{\"title\":broken-json";
    std::fs::write(&path, bytes).unwrap();

    let error = bounded(load_publish_document(
        &fixture.pool,
        &fixture.ws,
        &fixture.chapter,
    ))
    .await
    .unwrap_err();
    assert!(format!("{error:#}").contains("publish.json"));
    assert_eq!(std::fs::read(path).unwrap(), bytes);
    fixture.close().await;
}

#[tokio::test]
async fn thumbnail_defaults_use_the_series_name_and_chapter_number() {
    let fixture = bounded(Fixture::new(SERIES, "12")).await;
    let editor = bounded(get_chapter_thumbnails(
        &fixture.pool,
        &fixture.ws,
        &fixture.chapter,
    ))
    .await
    .unwrap();
    assert_eq!(editor.title, SERIES);
    assert_eq!(editor.badge, "CHƯƠNG 12");
    assert!(editor.generated.is_none());
    fixture.close().await;

    let long_name = "Đ".repeat(150);
    let fixture = bounded(Fixture::new(&long_name, "12")).await;
    let editor = bounded(get_chapter_thumbnails(
        &fixture.pool,
        &fixture.ws,
        &fixture.chapter,
    ))
    .await
    .unwrap();
    assert_eq!(editor.title, "Đ".repeat(120));
    assert_eq!(editor.title.chars().count(), 120);
    fixture.close().await;
}

#[tokio::test]
async fn thumbnail_saved_badge_and_fresh_source_selection_are_preserved() {
    let fixture = bounded(Fixture::new(SERIES, "12")).await;
    fixture.write_thumbnail_set("saved", "CHƯƠNG 1–10", &["panel-a", "panel-b"]);

    let editor = bounded(get_chapter_thumbnails(
        &fixture.pool,
        &fixture.ws,
        &fixture.chapter,
    ))
    .await
    .unwrap();
    assert_eq!(editor.badge, "CHƯƠNG 1–10");
    let generated = editor.generated.unwrap();
    assert_eq!(generated.source_ids, ["panel-a", "panel-b"]);

    fixture.write_thumbnail_set("saved", "CHƯƠNG 1–10", &["panel-a", "missing-panel"]);
    let stale = bounded(get_chapter_thumbnails(
        &fixture.pool,
        &fixture.ws,
        &fixture.chapter,
    ))
    .await
    .unwrap();
    assert!(stale.generated.is_none());
    fixture.close().await;
}
