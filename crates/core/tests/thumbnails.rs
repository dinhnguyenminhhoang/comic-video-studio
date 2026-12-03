use pipeline_core::Workspace;
use pipeline_core::db::{SqlitePool, connect_and_migrate, create_series, upsert_chapter};
use pipeline_core::job::{JobEngine, ResourceLimits};
use pipeline_core::models::ReadingDirection;
use pipeline_core::thumbnails::{
    ensure_chapter_thumbnails, generate_chapter_thumbnails, generate_compilation_thumbnails,
    get_chapter_thumbnails, get_compilation_thumbnails, select_chapter_thumbnail,
};
use std::time::Duration;

struct Fixture {
    pool: SqlitePool,
    ws: Workspace,
    engine: JobEngine,
    chapter: String,
}

impl Fixture {
    async fn new() -> Self {
        let ws = Workspace::new(
            std::env::temp_dir().join(format!("thumbnail-test-{}", uuid::Uuid::new_v4())),
        );
        ws.ensure_initialized().unwrap();
        let pool = connect_and_migrate(&ws.db_path()).await.unwrap();
        let series = create_series(
            &pool,
            "Truyện thử nghiệm",
            "auto",
            ReadingDirection::Ltr,
            "",
        )
        .await
        .unwrap();
        let chapter = upsert_chapter(&pool, &series.id, "2", "").await.unwrap();
        let image = image::RgbImage::from_fn(360, 600, |x, y| {
            image::Rgb([(x % 255) as u8, (y % 255) as u8, ((x + y) % 255) as u8])
        });
        image.save(ws.root().join("source.png")).unwrap();
        sqlx::query("INSERT INTO pages (id, chapter_id, idx, file, hash, width, height) VALUES ('page', ?, 0, 'source.png', 'hash', 360, 600)")
            .bind(&chapter.id).execute(&pool).await.unwrap();
        for (index, id) in ["kept", "excluded"].iter().enumerate() {
            sqlx::query(
                "INSERT INTO panels (id, page_id, idx, bbox_json) VALUES (?, 'page', ?, ?)",
            )
            .bind(id)
            .bind(index as i64)
            .bind(format!(
                "{{\"x\":0,\"y\":{},\"w\":360,\"h\":300}}",
                index * 300
            ))
            .execute(&pool)
            .await
            .unwrap();
        }
        sqlx::query("INSERT INTO visual_decisions (visual_id, chapter_id, page_id, panel_id, excluded, manual, reason) VALUES ('excluded', ?, 'page', 'excluded', 1, 1, 'Không dùng')")
            .bind(&chapter.id).execute(&pool).await.unwrap();
        let engine = JobEngine::new(pool.clone(), ResourceLimits::default());
        Self {
            pool,
            ws,
            engine,
            chapter: chapter.id,
        }
    }
    async fn close(self) {
        self.pool.close().await;
        assert_eq!(
            self.ws.root().parent(),
            Some(std::env::temp_dir().as_path())
        );
        for _ in 0..5 {
            if std::fs::remove_dir_all(self.ws.root()).is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

#[tokio::test]
async fn only_kept_images_are_available_and_invalid_selections_create_no_job() {
    let fixture = Fixture::new().await;
    let editor = get_chapter_thumbnails(&fixture.pool, &fixture.ws, &fixture.chapter)
        .await
        .unwrap();
    assert_eq!(editor.sources.len(), 1);
    assert_eq!(editor.sources[0].id, "kept");
    assert_eq!(editor.badge, "CHƯƠNG 2");
    assert!(editor.generated.is_none());
    for ids in [
        vec!["excluded".into()],
        vec!["other-chapter".into()],
        vec!["kept".into(), "kept".into()],
    ] {
        assert!(
            generate_chapter_thumbnails(
                &fixture.pool,
                &fixture.ws,
                &fixture.engine,
                &fixture.chapter,
                "Tiêu đề",
                "",
                &ids
            )
            .await
            .is_err()
        );
    }
    assert!(
        generate_chapter_thumbnails(
            &fixture.pool,
            &fixture.ws,
            &fixture.engine,
            &fixture.chapter,
            "",
            "",
            &[]
        )
        .await
        .is_err()
    );
    let jobs: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM jobs")
        .fetch_one(&fixture.pool)
        .await
        .unwrap();
    assert_eq!(jobs, 0);
    fixture.close().await;
}

#[tokio::test]
#[ignore = "Requires local Python worker and Vietnamese font; no network or AI API"]
async fn real_worker_exports_valid_variants_and_preserves_the_selected_thumbnail() {
    let fixture = Fixture::new().await;
    let set = generate_chapter_thumbnails(
        &fixture.pool,
        &fixture.ws,
        &fixture.engine,
        &fixture.chapter,
        "Đại quản gia",
        "CHƯƠNG 2",
        &["kept".into()],
    )
    .await
    .unwrap();
    assert_eq!(set.variants.len(), 3);
    for variant in &set.variants {
        assert_eq!(
            image::image_dimensions(&variant.abs_path).unwrap(),
            (3840, 2160)
        );
        assert!(variant.bytes < 2_000_000);
    }
    let (status, attempts): (String, i64) =
        sqlx::query_as("SELECT status, attempts FROM jobs WHERE item_key='youtube_thumbnails'")
            .fetch_one(&fixture.pool)
            .await
            .unwrap();
    assert_eq!(status, "succeeded");
    assert_eq!(attempts, 1);
    let selected = select_chapter_thumbnail(&fixture.pool, &fixture.ws, &fixture.chapter, "hero")
        .await
        .unwrap();
    let hero = selected.variants.iter().find(|v| v.id == "hero").unwrap();
    assert_eq!(
        std::fs::read(&selected.primary_abs_path).unwrap(),
        std::fs::read(&hero.abs_path).unwrap()
    );
    std::fs::remove_file(&selected.primary_abs_path).unwrap();
    ensure_chapter_thumbnails(
        &fixture.pool,
        &fixture.ws,
        &fixture.engine,
        &fixture.chapter,
    )
    .await
    .unwrap();
    let loaded = get_chapter_thumbnails(&fixture.pool, &fixture.ws, &fixture.chapter)
        .await
        .unwrap()
        .generated
        .unwrap();
    assert_eq!(loaded.selected_variant, "hero");
    assert_eq!(
        std::fs::read(&loaded.primary_abs_path).unwrap(),
        std::fs::read(&hero.abs_path).unwrap()
    );
    assert!(
        select_chapter_thumbnail(&fixture.pool, &fixture.ws, &fixture.chapter, "../outside")
            .await
            .is_err()
    );
    let jobs: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM jobs")
        .fetch_one(&fixture.pool)
        .await
        .unwrap();
    assert_eq!(jobs, 1);
    pipeline_core::library::update_chapter(&fixture.pool, &fixture.ws, &fixture.chapter, "3", "")
        .await
        .unwrap();
    let renamed = get_chapter_thumbnails(&fixture.pool, &fixture.ws, &fixture.chapter)
        .await
        .unwrap()
        .generated
        .unwrap();
    assert_eq!(renamed.selected_variant, "hero");
    assert!(std::path::Path::new(&renamed.primary_abs_path).is_file());
    assert!(
        renamed
            .variants
            .iter()
            .all(|variant| std::path::Path::new(&variant.abs_path).is_file())
    );
    fixture.close().await;
}

#[tokio::test]
async fn compilation_thumbnails_aggregate_kept_sources_across_chapters_with_range_badge() {
    let fixture = Fixture::new().await;
    let series_id: String = sqlx::query_scalar("SELECT series_id FROM chapters WHERE id = ?")
        .bind(&fixture.chapter)
        .fetch_one(&fixture.pool)
        .await
        .unwrap();
    let ch10 = upsert_chapter(&fixture.pool, &series_id, "10", "")
        .await
        .unwrap();
    let ch12 = upsert_chapter(&fixture.pool, &series_id, "12", "")
        .await
        .unwrap();

    sqlx::query(
        "INSERT INTO pages (id, chapter_id, idx, file, hash, width, height) VALUES ('page10', ?, 0, 'source.png', 'h10', 360, 600)",
    )
    .bind(&ch10.id)
    .execute(&fixture.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO panels (id, page_id, idx, bbox_json) VALUES ('p10-kept', 'page10', 0, '{\"x\":0,\"y\":0,\"w\":360,\"h\":300}')",
    )
    .execute(&fixture.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO panels (id, page_id, idx, bbox_json) VALUES ('p10-excluded', 'page10', 1, '{\"x\":0,\"y\":300,\"w\":360,\"h\":300}')",
    )
    .execute(&fixture.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO visual_decisions (visual_id, chapter_id, page_id, panel_id, excluded, manual, reason) VALUES ('p10-excluded', ?, 'page10', 'p10-excluded', 1, 1, 'Không dùng')",
    )
    .bind(&ch10.id)
    .execute(&fixture.pool)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO pages (id, chapter_id, idx, file, hash, width, height) VALUES ('page12', ?, 0, 'source.png', 'h12', 360, 600)",
    )
    .bind(&ch12.id)
    .execute(&fixture.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO panels (id, page_id, idx, bbox_json) VALUES ('p12-kept', 'page12', 0, '{\"x\":0,\"y\":0,\"w\":360,\"h\":300}')",
    )
    .execute(&fixture.pool)
    .await
    .unwrap();

    let comp_id = uuid::Uuid::new_v4().to_string();
    let chapter_ids_json = serde_json::to_string(&vec![&ch10.id, &ch12.id]).unwrap();
    sqlx::query(
        "INSERT INTO compilations (id, series_id, source, chapter_ids_json, from_number, to_number, status) VALUES (?, ?, 'quick', ?, '10', '12', 'succeeded')",
    )
    .bind(&comp_id)
    .bind(&series_id)
    .bind(&chapter_ids_json)
    .execute(&fixture.pool)
    .await
    .unwrap();

    let editor = get_compilation_thumbnails(&fixture.pool, &fixture.ws, &comp_id)
        .await
        .unwrap();
    assert_eq!(editor.title, "Truyện thử nghiệm");
    assert_eq!(editor.badge, "CHƯƠNG 10–12");
    assert_eq!(editor.sources.len(), 2);
    assert_eq!(editor.sources[0].id, "p10-kept");
    assert!(editor.sources[0].label.starts_with("Ch.10 · "));
    assert_eq!(editor.sources[1].id, "p12-kept");
    assert!(editor.sources[1].label.starts_with("Ch.12 · "));
    assert!(editor.generated.is_none());

    for ids in [
        vec!["p10-excluded".to_string()],
        vec!["kept".to_string()],
        vec!["p10-kept".to_string(), "p10-kept".to_string()],
    ] {
        assert!(
            generate_compilation_thumbnails(
                &fixture.pool,
                &fixture.ws,
                &fixture.engine,
                &comp_id,
                "Tiêu đề",
                "CHƯƠNG 10–12",
                &ids
            )
            .await
            .is_err()
        );
    }
    assert!(
        generate_compilation_thumbnails(
            &fixture.pool,
            &fixture.ws,
            &fixture.engine,
            &comp_id,
            "",
            "CHƯƠNG 10–12",
            &[]
        )
        .await
        .is_err()
    );
    let jobs: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM jobs")
        .fetch_one(&fixture.pool)
        .await
        .unwrap();
    assert_eq!(jobs, 0);
    fixture.close().await;
}
