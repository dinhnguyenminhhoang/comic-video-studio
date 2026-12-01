//! Chapter groups, using isolated SQLite workspaces and a loopback-only HTTP site.
//! Production runs deliberately stop at the missing-model preflight, before keyring/provider I/O.
use futures_util::FutureExt;
use image::{DynamicImage, ImageBuffer, ImageFormat, Rgb, RgbImage};
use pipeline_core::Workspace;
use pipeline_core::automation::{Automation, list_runs};
use pipeline_core::compilation::{self, Compilation, SeriesGrouping};
use pipeline_core::db::*;
use pipeline_core::job::{JobEngine, ResourceLimits};
use pipeline_core::models::*;
use pipeline_core::trigger::{delete_trigger, due_series, get_trigger, save_trigger};
use pipeline_core::video_merge::{MergePart, merge_srt, merge_videos, time_markers};
use pipeline_core::workspace::sha256_hex;
use std::collections::HashMap;
use std::io::Cursor;
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::Command;
use tokio::time::timeout;

const TEST_LIMIT: Duration = Duration::from_secs(60);
const SERIES_PATH: &str = "/series/my-series";

// Catch assertion failures as well as timeouts so even failing regression tests remove their DBs.
macro_rules! integration_test {
    ($name:ident, |$env:ident| $body:block) => {
        #[tokio::test]
        async fn $name() {
            let $env = timeout(Duration::from_secs(20), Env::new())
                .await
                .expect("temporary fixture initialization timed out");
            let result =
                timeout(TEST_LIMIT, AssertUnwindSafe(async { $body }).catch_unwind()).await;
            $env.close().await;
            match result {
                Ok(Ok(())) => (),
                Ok(Err(panic)) => std::panic::resume_unwind(panic),
                Err(error) => panic!("{} timed out: {error}", stringify!($name)),
            }
        }
    };
}

struct TempRoot {
    path: PathBuf,
    cleanup_attempted: bool,
}

impl TempRoot {
    fn new() -> Self {
        Self {
            path: std::env::temp_dir()
                .join(format!("chapter groups O'Brien {}", uuid::Uuid::new_v4())),
            cleanup_attempted: false,
        }
    }

    fn remove(&self) -> std::io::Result<()> {
        assert_eq!(self.path.parent(), Some(std::env::temp_dir().as_path()));
        match std::fs::remove_dir_all(&self.path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }
}

impl Drop for TempRoot {
    fn drop(&mut self) {
        if self.cleanup_attempted {
            return;
        }
        // Fallback for a failure during fixture initialization.
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            match self.remove() {
                Ok(()) => return,
                Err(error) if std::time::Instant::now() >= deadline => {
                    eprintln!(
                        "Temporary workspace cleanup failed ({}): {error}",
                        self.path.display()
                    );
                    return;
                }
                Err(_) => std::thread::sleep(Duration::from_millis(100)),
            }
        }
    }
}

struct Env {
    pool: SqlitePool,
    ws: Workspace,
    series: Series,
    temp: TempRoot,
}

impl Env {
    async fn new() -> Self {
        let temp = TempRoot::new();
        let ws = Workspace::new(&temp.path);
        ws.ensure_initialized().unwrap();
        let pool = timeout(Duration::from_secs(15), connect_and_migrate(&ws.db_path()))
            .await
            .unwrap()
            .unwrap();
        let series = create_series(&pool, "My Series", "ko", ReadingDirection::Rtl, "")
            .await
            .unwrap();
        // Keep the safe preflight boundary explicit if defaults acquire a model in the future.
        let mut settings = AppSettings::default();
        for profile in settings.task_profiles.values_mut() {
            profile.model.clear();
        }
        pipeline_core::settings::save_settings(&pool, &settings)
            .await
            .unwrap();
        Self {
            pool,
            ws,
            series,
            temp,
        }
    }

    async fn close(mut self) {
        timeout(Duration::from_secs(5), self.pool.close())
            .await
            .unwrap();
        // SQLite's Windows WAL handles can take a moment to be released.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            match self.temp.remove() {
                Ok(()) => {
                    self.temp.cleanup_attempted = true;
                    return;
                }
                Err(error) if tokio::time::Instant::now() >= deadline => {
                    eprintln!(
                        "Temporary workspace cleanup failed ({}): {error}",
                        self.temp.path.display()
                    );
                    self.temp.cleanup_attempted = true;
                    return;
                }
                Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
            }
        }
    }

    fn auto(&self) -> Automation {
        Automation::new(
            self.pool.clone(),
            self.ws.clone(),
            JobEngine::new(self.pool.clone(), ResourceLimits::default()),
        )
    }

    async fn imported(&self, number: &str) -> Chapter {
        let chapter = upsert_chapter(&self.pool, &self.series.id, number, "")
            .await
            .unwrap();
        let bytes = noisy_png(number.bytes().map(u32::from).sum());
        let dir = self
            .ws
            .ensure_chapter_dirs(&self.series.slug, &slugify(number))
            .unwrap();
        let file = dir.join("pages/0001.png");
        std::fs::write(&file, &bytes).unwrap();
        let relative = file
            .strip_prefix(self.ws.root())
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        sqlx::query("INSERT INTO pages (id, chapter_id, idx, file, hash, width, height) VALUES (?, ?, 0, ?, ?, 256, 256)")
            .bind(uuid::Uuid::new_v4().to_string()).bind(&chapter.id)
            .bind(relative).bind(sha256_hex(&bytes)).execute(&self.pool).await.unwrap();
        get_chapter_by_id(&self.pool, &chapter.id)
            .await
            .unwrap()
            .unwrap()
    }

    fn video(&self, chapter: &Chapter) -> PathBuf {
        self.ws
            .chapter_dir(&self.series.slug, &slugify(&chapter.number))
            .join("render/final_1080p.mp4")
    }

    fn old_video(&self, chapter: &Chapter) {
        // Readiness only requires a nonempty file; no attempt to merge these sentinel bytes.
        std::fs::write(self.video(chapter), b"old video").unwrap();
    }

    async fn group(&self, from: f64, to: f64) -> Compilation {
        compilation::create_manual(&self.pool, &self.ws, &self.series.id, from, to, None)
            .await
            .unwrap()
            .remove(0)
    }

    async fn get(&self, id: &str) -> Compilation {
        compilation::get_compilation(&self.pool, id).await.unwrap()
    }

    async fn groups(&self) -> Vec<Compilation> {
        compilation::list_compilations(&self.pool, &self.ws)
            .await
            .unwrap()
    }

    async fn runs(&self) -> Vec<AutoRun> {
        list_runs(&self.pool, 200).await.unwrap()
    }

    async fn trigger(&self) -> SeriesTrigger {
        get_trigger(&self.pool, &self.series.id)
            .await
            .unwrap()
            .unwrap()
    }
}

fn noisy_png(seed: u32) -> Vec<u8> {
    let mut state = seed.wrapping_mul(2_654_435_761).wrapping_add(12_345);
    let img: RgbImage = ImageBuffer::from_fn(256, 256, |_, _| {
        state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        Rgb([(state >> 16) as u8, (state >> 8) as u8, state as u8])
    });
    let mut out = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(img)
        .write_to(&mut out, ImageFormat::Png)
        .unwrap();
    out.into_inner()
}

fn config(series_id: &str, source: &str, mode: TriggerMode) -> SeriesTriggerConfig {
    SeriesTriggerConfig {
        series_id: series_id.into(),
        enabled: true,
        mode,
        source_url: source.into(),
        link_filter: String::new(),
        image_filter: String::new(),
        min_dimension: 100,
        min_pages: 1,
        interval_minutes: 60,
        max_per_check: 10,
        auto_produce: false,
        last_chapter: None,
    }
}

fn grouping(series_id: &str, size: u32, start: Option<f64>, end: Option<f64>) -> SeriesGrouping {
    SeriesGrouping {
        series_id: series_id.into(),
        group_size: size,
        range_start: start,
        range_end: end,
        merge_partial: false,
    }
}

integration_test!(settings_reject_invalid_groups_without_writing, |env| {
    let cfg = config(
        &env.series.id,
        "http://127.0.0.1:1/series/my-series",
        TriggerMode::List,
    );
    let mut invalid = vec![
        grouping(&env.series.id, 0, None, None),
        grouping(&env.series.id, 51, None, None),
        grouping(&env.series.id, 2, Some(-1.0), None),
        grouping(&env.series.id, 2, None, Some(-1.0)),
        grouping(&env.series.id, 2, Some(3.0), Some(2.0)),
        grouping("another-series", 2, None, None),
    ];
    for n in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        invalid.push(grouping(&env.series.id, 2, Some(n), None));
        invalid.push(grouping(&env.series.id, 2, None, Some(n)));
    }
    for group in invalid {
        assert!(
            compilation::save_follow_settings(&env.pool, &cfg, &group)
                .await
                .is_err(),
            "{group:?}"
        );
        assert!(
            get_trigger(&env.pool, &env.series.id)
                .await
                .unwrap()
                .is_none()
        );
    }
    assert_eq!(
        compilation::get_grouping(&env.pool, &env.series.id)
            .await
            .unwrap(),
        SeriesGrouping::single(&env.series.id)
    );
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM series_grouping")
        .fetch_one(&env.pool)
        .await
        .unwrap();
    assert_eq!(count, 0);
});

integration_test!(
    settings_force_production_reset_and_preserve_progress_and_delete,
    |env| {
        let mut cfg = config(
            &env.series.id,
            "http://127.0.0.1:1/series/my-series",
            TriggerMode::List,
        );
        cfg.last_chapter = Some(99.0);
        save_trigger(&env.pool, &cfg).await.unwrap();
        let mut group = grouping(&env.series.id, 3, Some(5.0), Some(20.0));
        let saved = compilation::save_follow_settings(&env.pool, &cfg, &group)
            .await
            .unwrap();
        assert!(saved.config.auto_produce);
        assert_eq!(
            saved.config.last_chapter, None,
            "enabling grouping restarts at range_start"
        );
        assert_eq!(
            compilation::get_grouping(&env.pool, &env.series.id)
                .await
                .unwrap(),
            group
        );
        sqlx::query("UPDATE series_triggers SET last_chapter = 7 WHERE series_id = ?")
            .bind(&env.series.id)
            .execute(&env.pool)
            .await
            .unwrap();
        let saved = compilation::save_follow_settings(&env.pool, &cfg, &group)
            .await
            .unwrap();
        assert_eq!(
            saved.config.last_chapter,
            Some(7.0),
            "ignore stale progress from caller"
        );
        group.range_start = Some(10.0);
        assert_eq!(
            compilation::save_follow_settings(&env.pool, &cfg, &group)
                .await
                .unwrap()
                .config
                .last_chapter,
            None
        );
        delete_trigger(&env.pool, &env.series.id).await.unwrap();
        assert!(
            get_trigger(&env.pool, &env.series.id)
                .await
                .unwrap()
                .is_none()
        );
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM series_grouping")
            .fetch_one(&env.pool)
            .await
            .unwrap();
        assert_eq!(count, 0);
    }
);

integration_test!(
    manual_numeric_order_decimals_bounds_and_only_missing_videos,
    |env| {
        let mut ids = HashMap::new();
        for number in ["10", "2.5", "1", "3", "2", "11"] {
            ids.insert(number, env.imported(number).await);
        }
        upsert_chapter(&env.pool, &env.series.id, "4", "no pages")
            .await
            .unwrap();
        env.old_video(&ids["2.5"]);
        // Empty video is not a finished result.
        std::fs::write(env.video(&ids["3"]), []).unwrap();
        let group = env.group(2.0, 10.0).await;
        let expected: Vec<String> = ["2", "2.5", "3", "10"]
            .iter()
            .map(|n| ids[n].id.clone())
            .collect();
        assert_eq!(group.chapter_ids, expected);
        assert_eq!(
            (
                &*group.from_number,
                &*group.to_number,
                &*group.source,
                &*group.status
            ),
            ("2", "10", "quick", "waiting")
        );
        let runs = env.runs().await;
        assert_eq!(
            runs.iter()
                .rev()
                .map(|r| r.chapter_number.as_str())
                .collect::<Vec<_>>(),
            ["2", "3", "10"]
        );
        assert!(runs.iter().all(|r| r.status == JobStatus::Queued));
        let listed = env.groups().await;
        assert_eq!(listed[0].ready_count, 1);
        assert!(
            compilation::create_manual(&env.pool, &env.ws, &env.series.id, 2.0, 10.0, None)
                .await
                .is_err()
        );
        assert_eq!(env.groups().await.len(), 1);
        assert_eq!(env.runs().await.len(), 3);
    }
);

integration_test!(
    manual_step_splits_short_last_group_and_list_is_newest_first,
    |env| {
        for number in ["5", "2", "4", "1", "3"] {
            env.imported(number).await;
        }
        let groups = env
            .auto()
            .create_compilations(&env.series.id, 1.0, 5.0, Some(2))
            .await
            .unwrap();
        assert_eq!(
            groups
                .iter()
                .map(|g| (
                    g.from_number.as_str(),
                    g.to_number.as_str(),
                    g.chapter_ids.len()
                ))
                .collect::<Vec<_>>(),
            [("1", "2", 2), ("3", "4", 2), ("5", "5", 1)]
        );
        assert_eq!(
            env.groups().await.iter().map(|g| &g.id).collect::<Vec<_>>(),
            groups.iter().rev().map(|g| &g.id).collect::<Vec<_>>()
        );
        assert_eq!(env.runs().await.len(), 5);
    }
);

integration_test!(manual_rejects_empty_invalid_and_oversized_ranges, |env| {
    for (from, to, step) in [
        (1.0, 3.0, None),
        (-1.0, 3.0, None),
        (3.0, 1.0, None),
        (0.0, f64::NAN, None),
        (0.0, 1.0, Some(0)),
        (0.0, 1.0, Some(51)),
    ] {
        assert!(
            compilation::create_manual(&env.pool, &env.ws, &env.series.id, from, to, step)
                .await
                .is_err()
        );
    }
    for number in 1..=51 {
        env.imported(&number.to_string()).await;
    }
    assert!(
        compilation::create_manual(&env.pool, &env.ws, &env.series.id, 1.0, 51.0, None)
            .await
            .is_err()
    );
    assert!(env.groups().await.is_empty());
    assert!(env.runs().await.is_empty());
    let groups =
        compilation::create_manual(&env.pool, &env.ws, &env.series.id, 1.0, 51.0, Some(50))
            .await
            .unwrap();
    assert_eq!(
        groups
            .iter()
            .map(|g| g.chapter_ids.len())
            .collect::<Vec<_>>(),
        [50, 1]
    );
});

integration_test!(
    queue_waits_for_queued_and_running_members_despite_existing_videos,
    |env| {
        let one = env.imported("1").await;
        let two = env.imported("2").await;
        let group = env.group(1.0, 2.0).await;
        env.old_video(&one);
        env.old_video(&two);
        let auto = env.auto();
        assert!(
            auto.run_next().await.unwrap(),
            "process a queued member instead of merging"
        );
        assert_eq!(env.get(&group.id).await.status, "waiting");
        let runs = env.runs().await;
        assert_eq!(
            runs.iter().find(|r| r.chapter_id == one.id).unwrap().status,
            JobStatus::Failed
        );
        let second = runs.iter().find(|r| r.chapter_id == two.id).unwrap();
        assert_eq!(second.status, JobStatus::Queued);
        // A persisted running state models a concurrently executing worker without starting providers.
        sqlx::query("UPDATE auto_runs SET status = 'running' WHERE id = ?")
            .bind(&second.id)
            .execute(&env.pool)
            .await
            .unwrap();
        assert!(!auto.run_next().await.unwrap());
        let stored = env.get(&group.id).await;
        assert_eq!(stored.status, "waiting");
        assert!(stored.video_path.is_none());
        assert_eq!(env.groups().await[0].ready_count, 1);
    }
);

integration_test!(
    compilation_waits_for_the_shared_ffmpeg_slot_and_can_be_cancelled_while_waiting,
    |env| {
        let one = env.imported("1").await;
        let two = env.imported("2").await;
        env.old_video(&one);
        env.old_video(&two);
        let group = env.group(1.0, 2.0).await;
        let limits = ResourceLimits::default();
        let permit = limits.ffmpeg.clone().acquire_owned().await.unwrap();
        let auto = Automation::new(
            env.pool.clone(), env.ws.clone(), JobEngine::new(env.pool.clone(), limits.clone()),
        );
        let runner = auto.clone();
        let mut worker = tokio::spawn(async move { runner.run_next().await });
        assert!(timeout(Duration::from_millis(150), &mut worker).await.is_err(), "joining must wait while a chapter owns FFmpeg");
        assert_eq!(env.get(&group.id).await.status, "merging");
        assert_eq!(limits.ffmpeg.available_permits(), 0);
        assert!(auto.cancel_compilation(&group.id).await.unwrap());
        assert!(timeout(Duration::from_secs(2), worker).await.unwrap().unwrap().unwrap());
        let stored = env.get(&group.id).await;
        assert_eq!(stored.status, "cancelled");
        assert!(stored.video_path.is_none());
        drop(permit);
        assert_eq!(limits.ffmpeg.available_permits(), 1);
    }
);

async fn failed_member(env: &Env, with_old_video: bool) {
    let good = env.imported("1").await;
    let bad = env.imported("2").await;
    env.old_video(&good);
    let group = env.group(1.0, 2.0).await;
    if with_old_video {
        env.old_video(&bad);
    }
    let auto = env.auto();
    assert!(auto.run_next().await.unwrap());
    let runs = env.runs().await;
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].status, JobStatus::Failed);
    assert_eq!(runs[0].step, "preflight");
    let error = runs[0].error.as_ref().unwrap();
    assert!(error.contains("model"), "{error}");
    let jobs: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM jobs")
        .fetch_one(&env.pool)
        .await
        .unwrap();
    assert_eq!(
        jobs, 0,
        "missing-model preflight must precede provider/keyring access"
    );
    assert!(auto.run_next().await.unwrap());
    let blocked = env.get(&group.id).await;
    assert_eq!(blocked.status, "blocked");
    assert_eq!(
        blocked.error.as_deref(),
        Some(format!("Chương 2: {error}").as_str())
    );
    assert!(blocked.video_path.is_none());
    assert!(
        !auto.run_next().await.unwrap(),
        "blocked groups are not hot-looped by the queue"
    );
    if with_old_video {
        auto.retry_compilation(&group.id).await.unwrap();
    } else {
        compilation::retry(&env.pool, &env.ws, &group.id)
            .await
            .unwrap();
    }
    let retried = env.get(&group.id).await;
    assert_eq!(retried.status, "waiting");
    assert!(retried.error.is_none());
    assert!(retried.finished_at.is_none());
    let runs = env.runs().await;
    assert_eq!(runs.len(), 2);
    assert_eq!(runs[0].chapter_id, bad.id);
    assert_eq!(runs[0].status, JobStatus::Queued);
    assert!(runs.iter().all(|r| r.chapter_id != good.id));
}

integration_test!(
    queue_failed_member_blocks_with_its_error_and_retry_only_missing,
    |env| {
        failed_member(&env, false).await;
    }
);

integration_test!(
    queue_failed_member_old_video_is_not_a_good_result_on_retry,
    |env| {
        failed_member(&env, true).await;
    }
);

integration_test!(cancel_group_preserves_shared_member_runs, |env| {
    for n in ["1", "2", "3"] {
        env.imported(n).await;
    }
    let first = env.group(1.0, 2.0).await;
    let second = env.group(2.0, 3.0).await;
    assert_eq!(env.runs().await.len(), 3, "shared chapter has only one run");
    let auto = env.auto();
    assert!(auto.cancel_compilation(&first.id).await.unwrap());
    assert_eq!(env.get(&first.id).await.status, "cancelled");
    assert_eq!(env.get(&second.id).await.status, "waiting");
    let runs = env.runs().await;
    assert_eq!(
        runs.iter()
            .find(|r| r.chapter_number == "1")
            .unwrap()
            .status,
        JobStatus::Cancelled
    );
    assert!(
        runs.iter()
            .filter(|r| r.chapter_number != "1")
            .all(|r| r.status == JobStatus::Queued)
    );
    assert!(!auto.cancel_compilation(&first.id).await.unwrap());
    assert!(auto.cancel_compilation(&second.id).await.unwrap());
    assert!(
        env.runs()
            .await
            .iter()
            .all(|r| r.status == JobStatus::Cancelled)
    );
});

integration_test!(recovery_delete_guards_and_series_cascade, |env| {
    let chapter = env.imported("1").await;
    env.old_video(&chapter);
    let cfg = config(
        &env.series.id,
        "http://127.0.0.1:1/series/my-series",
        TriggerMode::List,
    );
    compilation::save_follow_settings(&env.pool, &cfg, &grouping(&env.series.id, 2, None, None))
        .await
        .unwrap();
    let group = env.group(1.0, 1.0).await;
    assert!(
        compilation::delete(&env.pool, &env.ws, &group.id)
            .await
            .is_err()
    );
    sqlx::query("UPDATE compilations SET status = 'merging' WHERE id = ?")
        .bind(&group.id)
        .execute(&env.pool)
        .await
        .unwrap();
    assert!(
        compilation::delete(&env.pool, &env.ws, &group.id)
            .await
            .is_err()
    );
    assert!(
        compilation::create_manual(&env.pool, &env.ws, &env.series.id, 1.0, 1.0, None)
            .await
            .is_err()
    );
    let auto = env.auto();
    let error = auto
        .delete_chapter(&chapter.id)
        .await
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("ghép"),
        "must reach the merge guard, not a queued-run guard: {error}"
    );
    assert!(
        get_chapter_by_id(&env.pool, &chapter.id)
            .await
            .unwrap()
            .is_some()
    );
    assert!(env.video(&chapter).exists());
    assert!(auto.delete_series(&env.series.id).await.is_err());
    assert_eq!(
        compilation::recover_interrupted(&env.pool).await.unwrap(),
        1
    );
    assert_eq!(env.get(&group.id).await.status, "waiting");
    assert_eq!(
        compilation::recover_interrupted(&env.pool).await.unwrap(),
        0
    );
    auto.cancel_compilation(&group.id).await.unwrap();
    assert!(auto.delete_series(&env.series.id).await.unwrap().is_empty());
    assert!(env.groups().await.is_empty());
    assert!(
        get_series_by_id(&env.pool, &env.series.id)
            .await
            .unwrap()
            .is_none()
    );
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM series_grouping")
        .fetch_one(&env.pool)
        .await
        .unwrap();
    assert_eq!(count, 0);
    assert!(!env.ws.root().join("series").join(&env.series.slug).exists());
});

integration_test!(
    finished_group_retry_and_deletion_do_not_require_producing_members_again,
    |env| {
        let chapter = env.imported("1").await;
        env.old_video(&chapter);
        let group = env.group(1.0, 1.0).await;
        // Seed a completed on-disk result to test lifecycle independently of FFmpeg availability.
        let folder = env
            .ws
            .root()
            .join("series")
            .join(&env.series.slug)
            .join("compilations")
            .join(format!("1-1-{}", &group.id[..8]));
        std::fs::create_dir_all(&folder).unwrap();
        let video = folder.join(format!("{}_chap_1-1_1080p.mp4", env.series.slug));
        std::fs::write(&video, b"finished group fixture").unwrap();
        std::fs::write(folder.join("chapters.txt"), "00:00 Chapter 1\n").unwrap();
        sqlx::query("UPDATE compilations SET status = 'succeeded', video_path = ?, finished_at = datetime('now') WHERE id = ?")
        .bind(video.display().to_string()).bind(&group.id).execute(&env.pool).await.unwrap();
        compilation::retry(&env.pool, &env.ws, &group.id)
            .await
            .unwrap();
        assert_eq!(env.get(&group.id).await.status, "waiting");
        assert!(env.runs().await.is_empty());
        assert!(video.exists());
        assert!(
            compilation::delete(&env.pool, &env.ws, &group.id)
                .await
                .is_err()
        );
        sqlx::query("UPDATE compilations SET status = 'succeeded' WHERE id = ?")
            .bind(&group.id)
            .execute(&env.pool)
            .await
            .unwrap();
        assert_eq!(
            compilation::delete(&env.pool, &env.ws, &group.id)
                .await
                .unwrap(),
            None
        );
        assert!(!folder.exists());
        assert!(env.groups().await.is_empty());
        assert!(env.video(&chapter).exists());
        assert!(
            get_chapter_by_id(&env.pool, &chapter.id)
                .await
                .unwrap()
                .is_some()
        );
    }
);

#[derive(Clone)]
enum Route {
    Html(String),
    Png(Vec<u8>),
    Status(u16),
}

#[derive(Clone, Default)]
struct SiteState {
    routes: Arc<Mutex<HashMap<String, Route>>>,
    hits: Arc<Mutex<Vec<String>>>,
}

struct Site {
    state: SiteState,
    base: String,
    server: tokio::task::JoinHandle<()>,
}

impl Drop for Site {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl Site {
    async fn start() -> Self {
        let state = SiteState::default();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server_state = state.clone();
        let server = tokio::spawn(async move {
            let mut connections = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        let Ok((stream, _)) = accepted else { break; };
                        let state = server_state.clone();
                        connections.spawn(async move {
                            let _ = timeout(Duration::from_secs(5), state.serve(stream)).await;
                        });
                    }
                    _ = connections.join_next(), if !connections.is_empty() => {}
                }
            }
        });
        Self {
            state,
            base,
            server,
        }
    }

    fn set(&self, path: &str, route: Route) {
        self.state.routes.lock().unwrap().insert(path.into(), route);
    }

    fn hits(&self, path: &str) -> usize {
        self.state
            .hits
            .lock()
            .unwrap()
            .iter()
            .filter(|p| p.as_str() == path)
            .count()
    }

    fn all_hits(&self) -> Vec<String> {
        self.state.hits.lock().unwrap().clone()
    }

    fn list(&self, numbers: &[u32]) {
        self.set(
            SERIES_PATH,
            Route::Html(format!(
                "<html><body>{}</body></html>",
                numbers
                    .iter()
                    .map(|n| format!("<a href=\"{SERIES_PATH}/chapter-{n}\">Chapter {n}</a>"))
                    .collect::<String>()
            )),
        );
    }

    fn chapter(&self, number: u32) {
        let image = format!("/img/{number}.png");
        self.set(&image, Route::Png(noisy_png(number)));
        self.set(
            &chapter_path(number),
            Route::Html(format!("<html><body><img src=\"{image}\"></body></html>")),
        );
    }

    fn config(&self, env: &Env, mode: TriggerMode) -> SeriesTriggerConfig {
        let path = if mode == TriggerMode::List {
            SERIES_PATH.to_string()
        } else {
            format!("{SERIES_PATH}/chapter-{{n}}")
        };
        config(&env.series.id, &format!("{}{path}", self.base), mode)
    }
}

impl SiteState {
    async fn serve(&self, mut stream: TcpStream) {
        let mut bytes = Vec::new();
        let mut chunk = [0; 1024];
        loop {
            let Ok(n) = stream.read(&mut chunk).await else {
                return;
            };
            if n == 0 {
                return;
            }
            bytes.extend_from_slice(&chunk[..n]);
            if bytes.windows(4).any(|w| w == b"\r\n\r\n") || bytes.len() > 16 * 1024 {
                break;
            }
        }
        let head = String::from_utf8_lossy(&bytes);
        let path = head
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .unwrap_or("/")
            .split('?')
            .next()
            .unwrap()
            .to_string();
        self.hits.lock().unwrap().push(path.clone());
        let route = self.routes.lock().unwrap().get(&path).cloned();
        let (status, content_type, body) = match route {
            Some(Route::Html(html)) => (200, "text/html; charset=utf-8", html.into_bytes()),
            Some(Route::Png(png)) => (200, "image/png", png),
            Some(Route::Status(status)) => (status, "text/plain", b"fixture failure".to_vec()),
            None => (404, "text/plain", b"not found".to_vec()),
        };
        let headers = format!(
            "HTTP/1.1 {status} Fixture\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all(headers.as_bytes()).await;
        let _ = stream.write_all(&body).await;
        let _ = stream.shutdown().await;
    }
}

fn chapter_path(number: u32) -> String {
    format!("{SERIES_PATH}/chapter-{number}")
}

async fn follow(env: &Env, site: &Site, mode: TriggerMode, group: &SeriesGrouping) {
    compilation::save_follow_settings(&env.pool, &site.config(env, mode), group)
        .await
        .unwrap();
}

async fn check(env: &Env) -> TriggerCheckResult {
    timeout(
        Duration::from_secs(20),
        env.auto().check_series(&env.series.id),
    )
    .await
    .unwrap()
    .unwrap()
}

async fn check_full_group(env: &Env, mode: TriggerMode, start: Option<f64>) {
    let site = Site::start().await;
    let first = start.unwrap_or(if mode == TriggerMode::List { 2.0 } else { 1.0 }) as u32;
    let mut listed = vec![10, first + 2, first + 1, first];
    if start.is_some() {
        listed.push(first - 1);
    }
    site.list(&listed);
    for n in first..=first + 3 {
        site.chapter(n);
    }
    let existing = env.imported(&(first + 1).to_string()).await;
    // A complete imported member is reused even when the site no longer serves its chapter.
    site.set(&chapter_path(first + 1), Route::Status(500));
    let group = grouping(&env.series.id, 3, start, Some((first + 3) as f64));
    let mut cfg = site.config(env, mode);
    cfg.max_per_check = 1; // Group size, rather than the single-chapter limit, controls grouping.
    compilation::save_follow_settings(&env.pool, &cfg, &group)
        .await
        .unwrap();
    let result = check(env).await;
    assert!(result.error.is_none(), "{result:?}");
    assert_eq!(
        result.imported,
        [first.to_string(), (first + 2).to_string()]
    );
    let groups = env.groups().await;
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].chapter_ids.len(), 3);
    assert_eq!(groups[0].chapter_ids[1], existing.id);
    assert_eq!(groups[0].from_number, first.to_string());
    assert_eq!(groups[0].to_number, (first + 2).to_string());
    assert_eq!(groups[0].source, "trigger");
    assert_eq!(groups[0].status, "waiting");
    let runs = env.runs().await;
    assert_eq!(
        runs.iter()
            .rev()
            .map(|r| r.chapter_number.clone())
            .collect::<Vec<_>>(),
        (first..=first + 2)
            .map(|n| n.to_string())
            .collect::<Vec<_>>()
    );
    assert!(
        runs.iter()
            .all(|r| r.source == "trigger" && r.status == JobStatus::Queued)
    );
    assert_eq!(
        env.trigger().await.config.last_chapter,
        Some((first + 2) as f64)
    );
    assert_eq!(site.hits(&chapter_path(first + 1)), 0);
    assert_eq!(site.hits(&format!("/img/{}.png", first + 1)), 0);
    assert_eq!(site.hits(&format!("/img/{first}.png")), 1);
    assert_eq!(site.hits(&format!("/img/{}.png", first + 2)), 1);
    assert_eq!(site.hits(&chapter_path(first + 3)), 0);
    let hits = site.all_hits();
    let second = check(env).await;
    assert!(second.error.is_none(), "{second:?}");
    assert!(second.imported.is_empty());
    assert_eq!(
        site.all_hits(),
        hits,
        "unfinished group gates all further downloads"
    );
    assert_eq!(env.groups().await.len(), 1);
    assert_eq!(env.runs().await.len(), 3);
}

integration_test!(
    grouped_list_from_start_reuses_imported_members_and_gates_next_check,
    |env| {
        check_full_group(&env, TriggerMode::List, Some(5.0)).await;
    }
);

integration_test!(
    grouped_template_from_start_reuses_imported_members_and_gates_next_check,
    |env| {
        check_full_group(&env, TriggerMode::Template, Some(5.0)).await;
    }
);

integration_test!(grouped_list_without_start_uses_first_numeric_link, |env| {
    check_full_group(&env, TriggerMode::List, None).await;
});

integration_test!(grouped_template_without_start_begins_at_one, |env| {
    check_full_group(&env, TriggerMode::Template, None).await;
});

async fn check_partial_group(env: &Env, mode: TriggerMode) {
    let site = Site::start().await;
    site.list(&[2, 1]);
    site.chapter(1);
    site.chapter(2);
    let mut group = grouping(&env.series.id, 3, Some(1.0), None);
    follow(env, &site, mode, &group).await;
    let result = check(env).await;
    assert!(result.error.is_none(), "{result:?}");
    assert!(result.imported.is_empty());
    assert!(env.groups().await.is_empty());
    assert!(env.runs().await.is_empty());
    assert!(
        list_chapters_by_series(&env.pool, &env.series.id)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(env.trigger().await.config.last_chapter, None);
    assert_eq!(
        site.hits("/img/1.png"),
        0,
        "no downloads until a complete group is available"
    );
    group.merge_partial = true;
    follow(env, &site, mode, &group).await;
    let result = check(env).await;
    assert!(result.error.is_none(), "{result:?}");
    assert_eq!(result.imported, ["1", "2"]);
    assert_eq!(env.groups().await[0].chapter_ids.len(), 2);
    assert_eq!(env.runs().await.len(), 2);
    assert_eq!(env.trigger().await.config.last_chapter, Some(2.0));
}

integration_test!(
    grouped_list_waits_for_full_group_unless_merge_partial,
    |env| {
        check_partial_group(&env, TriggerMode::List).await;
    }
);

integration_test!(
    grouped_template_waits_for_full_group_unless_merge_partial,
    |env| {
        check_partial_group(&env, TriggerMode::Template).await;
    }
);

async fn check_range_end(env: &Env, mode: TriggerMode) {
    let site = Site::start().await;
    site.list(&[4, 3, 2, 1]);
    for n in 1..=4 {
        site.chapter(n);
    }
    follow(
        env,
        &site,
        mode,
        &grouping(&env.series.id, 3, Some(1.0), Some(2.0)),
    )
    .await;
    let result = check(env).await;
    assert!(result.error.is_none(), "{result:?}");
    assert_eq!(
        result.imported,
        ["1", "2"],
        "range_end releases a shorter final group"
    );
    let groups = env.groups().await;
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].chapter_ids.len(), 2);
    assert_eq!(env.trigger().await.config.last_chapter, Some(2.0));
    assert_eq!(site.hits(&chapter_path(3)), 0);
    assert_eq!(site.hits(&chapter_path(4)), 0);
    // Finish the scheduling state without invoking production, then check the exhausted range.
    env.auto().cancel_compilation(&groups[0].id).await.unwrap();
    let result = check(env).await;
    assert!(result.error.is_none(), "{result:?}");
    assert!(result.imported.is_empty());
    assert_eq!(env.groups().await.len(), 1);
    assert_eq!(site.hits(&chapter_path(3)), 0);
    assert_eq!(site.hits(&chapter_path(4)), 0);
    assert_eq!(site.hits("/img/3.png"), 0);
}

integration_test!(
    grouped_list_range_end_releases_last_group_and_bounds_downloads,
    |env| {
        check_range_end(&env, TriggerMode::List).await;
    }
);

integration_test!(
    grouped_template_range_end_releases_last_group_and_bounds_downloads,
    |env| {
        check_range_end(&env, TriggerMode::Template).await;
    }
);

async fn check_interrupted_download(env: &Env, mode: TriggerMode) {
    let site = Site::start().await;
    site.list(&[3, 2, 1]);
    for n in 1..=3 {
        site.chapter(n);
    }
    // Existence probes pass in template mode; the second chapter's image then fails to download.
    site.set("/img/2.png", Route::Status(500));
    follow(
        env,
        &site,
        mode,
        &grouping(&env.series.id, 3, Some(1.0), None),
    )
    .await;
    let first = check(env).await;
    assert!(first.error.is_some(), "{first:?}");
    assert_eq!(first.imported, ["1"]);
    assert!(
        env.groups().await.is_empty(),
        "a partially downloaded group must not be queued"
    );
    assert!(env.runs().await.is_empty());
    assert_eq!(env.trigger().await.config.last_chapter, None);
    let chapters = list_chapters_by_series(&env.pool, &env.series.id)
        .await
        .unwrap();
    assert_eq!(chapters.len(), 1);
    assert_eq!(chapters[0].number, "1");
    let first_id = chapters[0].id.clone();
    let first_hits = site.hits(&chapter_path(1));
    assert_eq!(site.hits("/img/1.png"), 1);
    site.chapter(2);
    let resumed = check(env).await;
    assert!(resumed.error.is_none(), "{resumed:?}");
    assert_eq!(resumed.imported, ["2", "3"]);
    assert_eq!(
        site.hits(&chapter_path(1)),
        first_hits,
        "reuse the completed import, including its HTML"
    );
    assert_eq!(site.hits("/img/1.png"), 1);
    let groups = env.groups().await;
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].chapter_ids[0], first_id);
    assert_eq!(groups[0].chapter_ids.len(), 3);
    assert_eq!(env.runs().await.len(), 3);
    assert_eq!(env.trigger().await.config.last_chapter, Some(3.0));
}

integration_test!(
    grouped_list_failed_download_resumes_without_redownloading_or_early_queue,
    |env| {
        check_interrupted_download(&env, TriggerMode::List).await;
    }
);

integration_test!(
    grouped_template_failed_download_resumes_without_redownloading_or_early_queue,
    |env| {
        check_interrupted_download(&env, TriggerMode::Template).await;
    }
);

async fn local_trigger_group(env: &Env) -> (Site, Compilation) {
    let site = Site::start().await;
    site.list(&[2, 1]);
    env.imported("1").await;
    let ready = env.imported("2").await;
    env.old_video(&ready);
    follow(
        env,
        &site,
        TriggerMode::List,
        &grouping(&env.series.id, 2, Some(1.0), None),
    )
    .await;
    let result = check(env).await;
    assert!(result.error.is_none(), "{result:?}");
    assert!(result.imported.is_empty());
    (site, env.groups().await.remove(0))
}

async fn retry_state(env: &Env, id: &str) -> (i64, bool) {
    sqlx::query_as("SELECT retries, retryable FROM compilations WHERE id = ?")
        .bind(id)
        .fetch_one(&env.pool)
        .await
        .unwrap()
}

integration_test!(
    grouped_failed_production_auto_retries_at_most_three_times,
    |env| {
        let (site, group) = local_trigger_group(&env).await;
        let auto = env.auto();
        for retries in 0..=3 {
            assert!(auto.run_next().await.unwrap()); // Missing-model preflight.
            assert!(auto.run_next().await.unwrap()); // Records the blocking member error.
            assert_eq!(env.get(&group.id).await.status, "blocked");
            assert_eq!(retry_state(&env, &group.id).await, (retries, true));
            let hits = site.all_hits();
            let result = check(&env).await;
            assert_eq!(site.all_hits(), hits);
            assert!(result.imported.is_empty());
            if retries < 3 {
                assert!(result.error.is_none(), "{result:?}");
                assert_eq!(env.get(&group.id).await.status, "waiting");
                assert_eq!(retry_state(&env, &group.id).await.0, retries + 1);
            } else {
                assert!(
                    result.error.is_some(),
                    "automatic retry limit must need user action"
                );
                assert_eq!(env.get(&group.id).await.status, "blocked");
            }
        }
        assert_eq!(
            env.runs().await.len(),
            4,
            "initial attempt and exactly three retries"
        );
        let result = check(&env).await;
        assert!(result.error.is_some());
        assert_eq!(env.runs().await.len(), 4);
    }
);

integration_test!(
    grouped_daily_budget_retry_does_not_consume_retry_allowance,
    |env| {
        let (_site, group) = local_trigger_group(&env).await;
        let auto = env.auto();
        assert!(auto.run_next().await.unwrap());
        assert!(auto.run_next().await.unwrap());
        // Inject only the budget classification after a real safe preflight failure: no paid request.
        for _ in 0..4 {
            sqlx::query("UPDATE compilations SET error = 'Chương 1: Daily API budget exceeded', retries = 3 WHERE id = ? AND status = 'blocked'")
            .bind(&group.id).execute(&env.pool).await.unwrap();
            let before = env.runs().await.len();
            let result = check(&env).await;
            assert!(result.error.is_none(), "{result:?}");
            assert_eq!(env.get(&group.id).await.status, "waiting");
            assert_eq!(retry_state(&env, &group.id).await, (3, true));
            assert_eq!(env.runs().await.len(), before + 1);
            assert!(auto.run_next().await.unwrap());
            assert!(auto.run_next().await.unwrap());
        }
    }
);

integration_test!(
    grouped_cancelled_member_blocks_and_is_never_automatically_retried,
    |env| {
        let (site, group) = local_trigger_group(&env).await;
        let auto = env.auto();
        let run = env.runs().await.remove(0);
        assert!(auto.cancel_run(&run.id).await.unwrap());
        assert!(auto.run_next().await.unwrap());
        let stored = env.get(&group.id).await;
        assert_eq!(stored.status, "blocked");
        assert!(stored.error.unwrap().contains("Chương 1"));
        assert_eq!(retry_state(&env, &group.id).await, (0, false));
        let hits = site.all_hits();
        for _ in 0..4 {
            let result = check(&env).await;
            assert!(result.error.is_some());
            assert!(result.imported.is_empty());
            assert!(!auto.run_next().await.unwrap());
        }
        assert_eq!(site.all_hits(), hits);
        assert_eq!(env.runs().await.len(), 1);
        assert_eq!(env.runs().await[0].status, JobStatus::Cancelled);
    }
);

async fn check_single_mode(env: &Env, mode: TriggerMode) {
    let site = Site::start().await;
    site.list(&[3, 2, 1]);
    for n in 1..=3 {
        site.chapter(n);
    }
    let mut cfg = site.config(env, mode);
    cfg.last_chapter = Some(0.0);
    cfg.max_per_check = 2;
    let saved =
        compilation::save_follow_settings(&env.pool, &cfg, &SeriesGrouping::single(&env.series.id))
            .await
            .unwrap();
    assert!(
        !saved.config.auto_produce,
        "single mode does not force auto-production"
    );
    let first = check(env).await;
    assert!(first.error.is_none(), "{first:?}");
    assert_eq!(first.imported, ["1", "2"]);
    assert_eq!(env.trigger().await.config.last_chapter, Some(2.0));
    assert!(env.groups().await.is_empty());
    assert!(env.runs().await.is_empty());
    cfg = env.trigger().await.config;
    cfg.auto_produce = true;
    compilation::save_follow_settings(&env.pool, &cfg, &SeriesGrouping::single(&env.series.id))
        .await
        .unwrap();
    let next = check(env).await;
    assert!(next.error.is_none(), "{next:?}");
    assert_eq!(next.imported, ["3"]);
    assert!(env.groups().await.is_empty());
    let runs = env.runs().await;
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].chapter_number, "3");
    assert_eq!(runs[0].status, JobStatus::Queued);
}

integration_test!(
    group_size_one_preserves_list_download_and_auto_produce_behavior,
    |env| {
        check_single_mode(&env, TriggerMode::List).await;
    }
);

integration_test!(
    group_size_one_preserves_template_download_and_auto_produce_behavior,
    |env| {
        check_single_mode(&env, TriggerMode::Template).await;
    }
);

integration_test!(
    group_size_one_list_without_progress_only_records_the_latest_chapter,
    |env| {
        let site = Site::start().await;
        site.list(&[4, 3, 2]);
        let cfg = site.config(&env, TriggerMode::List);
        compilation::save_follow_settings(&env.pool, &cfg, &SeriesGrouping::single(&env.series.id))
            .await
            .unwrap();
        let result = check(&env).await;
        assert!(result.error.is_none(), "{result:?}");
        assert!(result.imported.is_empty());
        assert_eq!(env.trigger().await.config.last_chapter, Some(4.0));
        assert_eq!(site.all_hits(), [SERIES_PATH]);
        assert!(env.groups().await.is_empty());
        assert!(env.runs().await.is_empty());
    }
);

integration_test!(
    group_size_one_template_still_requires_initial_progress,
    |env| {
        let site = Site::start().await;
        let cfg = site.config(&env, TriggerMode::Template);
        compilation::save_follow_settings(&env.pool, &cfg, &SeriesGrouping::single(&env.series.id))
            .await
            .unwrap();
        let result = check(&env).await;
        assert!(result.error.is_some(), "{result:?}");
        assert!(result.imported.is_empty());
        assert!(site.all_hits().is_empty());
        assert!(env.groups().await.is_empty());
        assert!(env.runs().await.is_empty());
    }
);

// Limit encoders/decoders while allowing the independent SQLite/HTTP cases to run concurrently.
static MEDIA_SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

struct Media {
    ffmpeg: PathBuf,
    ffprobe: PathBuf,
}

impl Media {
    fn new() -> Self {
        let (ffmpeg, ffprobe) = pipeline_core::render::resolve_ffmpeg_binaries();
        Self {
            ffmpeg: ffmpeg.expect(
                "FFmpeg unavailable: media coverage cannot run; this is not a passing skip",
            ),
            ffprobe: ffprobe.expect(
                "ffprobe unavailable: media coverage cannot run; this is not a passing skip",
            ),
        }
    }

    async fn run(&self, program: &Path, args: &[String]) -> Vec<u8> {
        let child = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap_or_else(|error| panic!("Cannot start {}: {error}", program.display()));
        let output = timeout(Duration::from_secs(15), child.wait_with_output())
            .await
            .expect("local media command timed out")
            .unwrap();
        assert!(
            output.status.success(),
            "{} failed: {}",
            program.display(),
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    }

    async fn clip(
        &self,
        path: &Path,
        color: &str,
        size: &str,
        fps: u32,
        seconds: f64,
        audio: bool,
    ) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut args: Vec<String> = [
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
        ]
        .map(String::from)
        .into();
        args.push(format!("color=c={color}:s={size}:r={fps}:d={seconds}"));
        if audio {
            args.extend(["-f", "lavfi", "-i"].map(String::from));
            args.push(format!(
                "sine=frequency=440:sample_rate=48000:duration={seconds}"
            ));
        }
        args.extend(
            [
                "-map",
                "0:v:0",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-crf",
                "18",
                "-pix_fmt",
                "yuv420p",
                "-threads",
                "1",
                "-g",
                "24",
                "-bf",
                "0",
            ]
            .map(String::from),
        );
        if audio {
            args.extend(
                [
                    "-map",
                    "1:a:0",
                    "-c:a",
                    "aac",
                    "-b:a",
                    "64k",
                    "-ar",
                    "48000",
                    "-ac",
                    "2",
                    "-shortest",
                ]
                .map(String::from),
            );
        }
        args.push(path.display().to_string());
        self.run(&self.ffmpeg, &args).await;
    }

    async fn probe(&self, path: &Path) -> serde_json::Value {
        let mut args: Vec<String> = [
            "-v", "error", "-show_data_hash", "sha256", "-show_entries",
            "stream=codec_type,codec_name,profile,level,width,height,pix_fmt,r_frame_rate,time_base,sample_rate,channels,extradata_hash:format=duration",
            "-of", "json",
        ].map(String::from).into();
        args.push(path.display().to_string());
        serde_json::from_slice(&self.run(&self.ffprobe, &args).await).unwrap()
    }

    async fn decode(&self, path: &Path) {
        self.run(
            &self.ffmpeg,
            &[
                "-v".into(),
                "error".into(),
                "-xerror".into(),
                "-i".into(),
                path.display().to_string(),
                "-map".into(),
                "0:v:0".into(),
                "-map".into(),
                "0:a:0".into(),
                "-f".into(),
                "null".into(),
                "-".into(),
            ],
        )
        .await;
    }

    async fn pixel(&self, path: &Path, seconds: f64) -> Vec<u8> {
        let bytes = self
            .run(
                &self.ffmpeg,
                &[
                    "-v".into(),
                    "error".into(),
                    "-ss".into(),
                    seconds.to_string(),
                    "-i".into(),
                    path.display().to_string(),
                    "-frames:v".into(),
                    "1".into(),
                    "-vf".into(),
                    "scale=1:1".into(),
                    "-an".into(),
                    "-pix_fmt".into(),
                    "rgb24".into(),
                    "-f".into(),
                    "rawvideo".into(),
                    "pipe:1".into(),
                ],
            )
            .await;
        assert_eq!(bytes.len(), 3, "decode exactly one RGB pixel");
        bytes
    }
}

fn duration(probe: &serde_json::Value) -> f64 {
    probe["format"]["duration"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap()
}

fn stream<'a>(probe: &'a serde_json::Value, kind: &str) -> &'a serde_json::Value {
    probe["streams"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["codec_type"] == kind)
        .unwrap()
}

fn no_merge_temps(folder: &Path) {
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy();
        assert!(
            name != "concat.txt" && !name.ends_with(".tmp.mp4"),
            "merge left temporary artifact: {}",
            path.display()
        );
    }
}

fn srt_times(content: &str) -> Vec<(u32, u64, u64)> {
    fn millis(text: &str) -> u64 {
        let fields: Vec<u64> = text
            .trim()
            .split([':', ','])
            .map(|s| s.parse().unwrap())
            .collect();
        assert_eq!(fields.len(), 4);
        fields[0] * 3_600_000 + fields[1] * 60_000 + fields[2] * 1000 + fields[3]
    }
    content
        .trim()
        .split("\n\n")
        .map(|block| {
            let mut lines = block.lines();
            let index = lines.next().unwrap().parse().unwrap();
            let (start, end) = lines.next().unwrap().split_once(" --> ").unwrap();
            (index, millis(start), millis(end))
        })
        .collect()
}

#[test]
fn subtitle_offsets_include_missing_subtitle_parts_and_markers_cross_an_hour() {
    let srt = merge_srt(&[
        (
            "9\r\n00:00:00,100 --> 00:00:00,300\r\nfirst\r\nsecond line\r\n\r\n".into(),
            1500,
        ),
        (String::new(), 2000),
        ("42\n00:00:00,050 --> 00:00:00,500\nlast\n\n".into(), 1000),
    ]);
    assert_eq!(srt_times(&srt), [(1, 100, 300), (2, 3550, 4000)]);
    assert!(srt.contains("first\nsecond line"));
    assert_eq!(
        time_markers(&[
            ("one".into(), 59_900),
            ("two".into(), 3_541_100),
            ("three".into(), 1000)
        ]),
        "00:00 one\n00:59 two\n1:00:01 three\n"
    );
    assert_eq!(merge_srt(&[]), "");
    assert_eq!(time_markers(&[]), "");
}

integration_test!(
    merge_identical_formats_preserves_order_duration_subtitles_and_cleans_temps,
    |env| {
        let _slot = MEDIA_SLOTS.acquire().await.unwrap();
        let media = Media::new();
        let red = env.ws.root().join("first part's render/final_1080p.mp4");
        let blue = env.ws.root().join("second part/render/final_1080p.mp4");
        media.clip(&red, "red", "160x96", 24, 1.0, true).await;
        media.clip(&blue, "blue", "160x96", 24, 1.5, true).await;
        let p1 = media.probe(&red).await;
        let p2 = media.probe(&blue).await;
        assert_eq!(
            p1["streams"], p2["streams"],
            "fixture must exercise the identical-format concat path"
        );
        assert_eq!(stream(&p1, "video")["codec_name"], "h264");
        assert_eq!(stream(&p1, "audio")["codec_name"], "aac");
        assert_eq!(stream(&p1, "audio")["sample_rate"], "48000");
        assert_eq!(stream(&p1, "audio")["channels"], 2);
        std::fs::write(red.with_file_name("subs.srt"), "7\r\n00:00:00,100 --> 00:00:00,300\r\nred first\r\nline two\r\n\r\n12\r\n00:00:00,400 --> 00:00:00,700\r\nred last\r\n\r\n").unwrap();
        std::fs::write(
            blue.with_file_name("subs.srt"),
            "42\n00:00:00,050 --> 00:00:00,400\nblue\n\n",
        )
        .unwrap();
        let output = env.ws.root().join("joined video's output/chapters.mp4");
        timeout(
            Duration::from_secs(25),
            merge_videos(
                &[
                    MergePart {
                        label: "Red".into(),
                        video: red,
                    },
                    MergePart {
                        label: "Blue".into(),
                        video: blue,
                    },
                ],
                &output,
            ),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(output.extension().unwrap(), "mp4");
        assert!(std::fs::metadata(&output).unwrap().len() > 0);
        let joined = media.probe(&output).await;
        let expected = duration(&p1) + duration(&p2);
        assert!(
            (duration(&joined) - expected).abs() < 0.15,
            "joined duration: {}, expected {expected}",
            duration(&joined)
        );
        media.decode(&output).await;
        let a = media.pixel(&output, 0.25).await;
        let b = media.pixel(&output, duration(&p1) + 0.25).await;
        assert!(
            a[0] > 180 && a[1] < 70 && a[2] < 70,
            "first part must be red: {a:?}"
        );
        assert!(
            b[2] > 180 && b[0] < 70 && b[1] < 70,
            "second part must be blue: {b:?}"
        );
        let srt = std::fs::read_to_string(output.with_extension("srt")).unwrap();
        let offset = (duration(&p1) * 1000.0).round() as u64;
        assert_eq!(
            srt_times(&srt),
            [(1, 100, 300), (2, 400, 700), (3, offset + 50, offset + 400)]
        );
        assert!(srt.contains("red first\nline two"));
        assert!(srt.contains("red last"));
        assert!(srt.contains("blue"));
        assert_eq!(
            std::fs::read_to_string(output.parent().unwrap().join("chapters.txt")).unwrap(),
            "00:00 Red\n00:01 Blue\n"
        );
        no_merge_temps(output.parent().unwrap());
    }
);

integration_test!(
    merge_differing_resolution_and_fps_is_playable_at_first_size,
    |env| {
        let _slot = MEDIA_SLOTS.acquire().await.unwrap();
        let media = Media::new();
        let first = env.ws.root().join("part one/final_1080p.mp4");
        let second = env.ws.root().join("part two/final_1080p.mp4");
        media.clip(&first, "red", "160x96", 24, 1.0, true).await;
        media.clip(&second, "blue", "128x128", 30, 1.0, true).await;
        let p1 = media.probe(&first).await;
        let p2 = media.probe(&second).await;
        assert_ne!(p1["streams"], p2["streams"]);
        let output = env.ws.root().join("mixed output/final.mp4");
        timeout(
            Duration::from_secs(25),
            merge_videos(
                &[
                    MergePart {
                        label: "one".into(),
                        video: first,
                    },
                    MergePart {
                        label: "two".into(),
                        video: second,
                    },
                ],
                &output,
            ),
        )
        .await
        .unwrap()
        .unwrap();
        let probe = media.probe(&output).await;
        let video = stream(&probe, "video");
        assert_eq!(
            (video["width"].as_u64(), video["height"].as_u64()),
            (Some(160), Some(96))
        );
        assert_eq!(video["r_frame_rate"], "24/1");
        assert!((duration(&probe) - duration(&p1) - duration(&p2)).abs() < 0.25);
        media.decode(&output).await;
        let blue = media.pixel(&output, 1.25).await;
        assert!(
            i16::from(blue[2]) > i16::from(blue[0]) + 50
                && i16::from(blue[2]) > i16::from(blue[1]) + 50,
            "second clip survives reencoding: {blue:?}"
        );
        assert!(output.with_extension("srt").exists());
        assert!(output.parent().unwrap().join("chapters.txt").exists());
        no_merge_temps(output.parent().unwrap());
    }
);

integration_test!(
    merge_without_audio_is_an_error_and_writes_no_final_artifacts,
    |env| {
        let _slot = MEDIA_SLOTS.acquire().await.unwrap();
        let media = Media::new();
        let audible = env.ws.root().join("audible/final_1080p.mp4");
        let silent = env.ws.root().join("silent/final_1080p.mp4");
        media.clip(&audible, "red", "160x96", 24, 0.5, true).await;
        media.clip(&silent, "blue", "160x96", 24, 0.5, false).await;
        let output = env.ws.root().join("rejected/final.mp4");
        let error = timeout(
            Duration::from_secs(25),
            merge_videos(
                &[
                    MergePart {
                        label: "audible".into(),
                        video: audible,
                    },
                    MergePart {
                        label: "silent".into(),
                        video: silent,
                    },
                ],
                &output,
            ),
        )
        .await
        .unwrap()
        .unwrap_err()
        .to_string();
        assert!(error.contains("thiếu tiếng"), "{error}");
        assert!(!output.exists());
        assert!(!output.with_extension("srt").exists());
        assert!(!output.parent().unwrap().join("chapters.txt").exists());
        no_merge_temps(output.parent().unwrap());
    }
);

integration_test!(
    queue_merges_ready_group_remerges_success_and_deletes_finished_folder,
    |env| {
        let _slot = MEDIA_SLOTS.acquire().await.unwrap();
        let media = Media::new();
        let one = env.imported("1").await;
        let two = env.imported("2").await;
        media
            .clip(&env.video(&one), "red", "160x96", 24, 0.5, true)
            .await;
        media
            .clip(&env.video(&two), "blue", "160x96", 24, 0.5, true)
            .await;
        let group = env.group(1.0, 2.0).await;
        assert!(env.runs().await.is_empty());
        assert_eq!(env.groups().await[0].ready_count, 2);
        let auto = env.auto();
        assert!(auto.run_next().await.unwrap());
        let succeeded = env.get(&group.id).await;
        assert_eq!(
            succeeded.status, "succeeded",
            "merge error: {:?}",
            succeeded.error
        );
        assert!(succeeded.finished_at.is_some());
        let output = PathBuf::from(succeeded.video_path.unwrap());
        assert!(output.starts_with(env.ws.root()));
        assert!(output.exists());
        media.decode(&output).await;
        assert_eq!(env.groups().await[0].ready_count, 2);
        assert!(!auto.run_next().await.unwrap());
        // Preserve the existing output on retry; replacing it must work on Windows too.
        auto.retry_compilation(&group.id).await.unwrap();
        assert!(
            env.runs().await.is_empty(),
            "successful members are not reproduced"
        );
        assert_eq!(env.get(&group.id).await.status, "waiting");
        assert!(auto.run_next().await.unwrap());
        assert_eq!(
            env.get(&group.id).await.status,
            "succeeded",
            "retry must merge again"
        );
        media.decode(&output).await;
        no_merge_temps(output.parent().unwrap());
        assert_eq!(
            compilation::delete(&env.pool, &env.ws, &group.id)
                .await
                .unwrap(),
            None
        );
        assert!(!output.parent().unwrap().exists());
        assert!(
            compilation::get_compilation(&env.pool, &group.id)
                .await
                .is_err()
        );
        assert!(env.video(&one).exists() && env.video(&two).exists());
        assert_eq!(
            list_chapters_by_series(&env.pool, &env.series.id)
                .await
                .unwrap()
                .len(),
            2
        );
    }
);

integration_test!(
    grouped_successful_merge_makes_the_next_check_immediately_due,
    |env| {
        let _slot = MEDIA_SLOTS.acquire().await.unwrap();
        let media = Media::new();
        let site = Site::start().await;
        site.list(&[2, 1]);
        for n in ["1", "2"] {
            let chapter = env.imported(n).await;
            media
                .clip(&env.video(&chapter), "red", "160x96", 24, 0.5, true)
                .await;
        }
        follow(
            &env,
            &site,
            TriggerMode::List,
            &grouping(&env.series.id, 2, Some(1.0), None),
        )
        .await;
        assert!(check(&env).await.error.is_none());
        assert!(
            !due_series(&env.pool)
                .await
                .unwrap()
                .contains(&env.series.id)
        );
        assert!(
            env.trigger().await.next_check_at.unwrap()
                > env.trigger().await.last_checked_at.unwrap()
        );
        let group = env.groups().await.remove(0);
        assert!(env.auto().run_next().await.unwrap());
        let stored = env.get(&group.id).await;
        assert_eq!(stored.status, "succeeded", "{:?}", stored.error);
        assert!(Path::new(stored.video_path.as_ref().unwrap()).exists());
        assert_eq!(env.trigger().await.next_check_at, Some(0));
        assert!(
            due_series(&env.pool)
                .await
                .unwrap()
                .contains(&env.series.id)
        );
    }
);
