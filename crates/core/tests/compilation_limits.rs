use pipeline_core::{compilation, db, models::ReadingDirection, workspace::Workspace};

#[tokio::test]
#[ignore = "requires ffmpeg and ffprobe on PATH"]
async fn merge_one_hundred_clips() -> anyhow::Result<()> {
    use pipeline_core::video_merge::{MergePart, merge_videos};
    let dir = std::env::temp_dir().join(format!("merge-test-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir)?;
    let clip = dir.join("clip.mp4");
    let status = std::process::Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=s=160x90:r=25",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000",
            "-t",
            "0.4",
            "-c:v",
            "libx264",
            "-c:a",
            "aac",
        ])
        .arg(&clip)
        .status()?;
    assert!(status.success());
    std::fs::write(
        dir.join("subs.srt"),
        "1\n00:00:00,000 --> 00:00:00,300\nTest\n\n",
    )?;
    let parts: Vec<_> = (1..=100)
        .map(|n| MergePart::full(format!("Chapter {n}"), clip.clone()))
        .collect();
    let output = dir.join("merged.mp4");
    merge_videos(&parts, &output).await?;
    let subs = std::fs::read_to_string(output.with_extension("srt"))?;
    assert_eq!(subs.matches("Test").count(), 100);
    let probe = std::process::Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "csv=p=0",
        ])
        .arg(&output)
        .output()?;
    assert!(probe.status.success());
    let seconds: f64 = std::str::from_utf8(&probe.stdout)?.trim().parse()?;
    assert!((seconds - 40.0).abs() < 0.5, "{seconds}");
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn compilation_limit_is_per_video() -> anyhow::Result<()> {
    let dir = std::env::temp_dir().join(format!("group-size-{}", uuid::Uuid::new_v4()));
    let ws = Workspace::new(&dir);
    ws.ensure_initialized()?;
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await?;
    sqlx::migrate!("../../migrations").run(&pool).await?;
    let series = db::create_series(&pool, "Test", "en", ReadingDirection::Ltr, "").await?;
    let id = &series.id;
    for n in 1..=101 {
        let chapter = db::upsert_chapter(&pool, id, &n.to_string(), "").await?;
        sqlx::query("INSERT INTO pages(id,chapter_id,idx,file,hash,width,height) VALUES(?,?,0,'page','hash',1,1)")
            .bind(&chapter.id).bind(&chapter.id).execute(&pool).await?;
    }
    for size in [50, 100, 101] {
        let saved =
            sqlx::query("INSERT OR REPLACE INTO series_grouping(series_id,group_size) VALUES(?,?)")
                .bind(id)
                .bind(size)
                .execute(&pool)
                .await;
        assert_eq!(saved.is_ok(), size <= 100);
    }
    assert_eq!(compilation::get_grouping(&pool, id).await?.group_size, 100);
    assert!(
        compilation::create_manual(&pool, &ws, id, 1., 101., None)
            .await
            .is_err()
    );
    assert!(
        compilation::create_manual(&pool, &ws, id, 1., 101., Some(101))
            .await
            .is_err()
    );
    let single = compilation::create_manual(&pool, &ws, id, 2., 101., None).await?;
    assert_eq!(single[0].chapter_ids.len(), 100);
    let split = compilation::create_manual(&pool, &ws, id, 1., 101., Some(100)).await?;
    assert_eq!(split.len(), 2);
    assert_eq!(split[0].chapter_ids.len(), 100);
    assert_eq!(split[1].chapter_ids.len(), 1);
    assert_eq!(split[1].from_number, "101");
    pool.close().await;
    std::fs::remove_dir_all(dir)?;
    Ok(())
}
