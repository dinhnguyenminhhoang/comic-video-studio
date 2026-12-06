use anyhow::{anyhow, Result};
use clap::{Parser, Subcommand, ValueEnum};
use pipeline_core::ai::handoff::{handoff_dir, pending_requests};
use pipeline_core::ai::pipeline::{
    RunMode, generate_chapter_metadata, generate_compilation_metadata,
    run_generate_script_chapter, run_translate_chapter, run_vision_scene_chapter,
};
use pipeline_core::ai::verify::verify_provider_key_and_list_models;
use pipeline_core::automation::{produce_chapter_now, recover_interrupted_agent_runs};
use pipeline_core::compilation::compile_now;
use pipeline_core::db::{
    connect_and_migrate, create_series, get_chapter_by_id, get_chapter_cost_summary,
    get_series_by_id, get_series_by_slug, list_chapters_by_series, list_jobs, list_pages,
    list_series, recover_interrupted_jobs,
};
use pipeline_core::image_ops::{detect_page_text_ocr, inpaint_page_clean, split_page_panels};
use pipeline_core::importer::import_chapter;
use pipeline_core::job::{JobEngine, ResourceLimits};
use pipeline_core::models::{ProviderId, ReadingDirection};
use pipeline_core::render::{detect_ffmpeg_capabilities, render_chapter_video};
use pipeline_core::timeline::build_chapter_timeline;
use pipeline_core::tts::synthesize_chapter_tts;
use pipeline_core::web_import::import_chapter_from_url;
use pipeline_core::worker::WorkerClient;
use pipeline_core::Workspace;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliReadingDir {
    Rtl,
    Ltr,
    Vertical,
}

impl From<CliReadingDir> for ReadingDirection {
    fn from(v: CliReadingDir) -> Self {
        match v {
            CliReadingDir::Rtl => ReadingDirection::Rtl,
            CliReadingDir::Ltr => ReadingDirection::Ltr,
            CliReadingDir::Vertical => ReadingDirection::Vertical,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliProvider {
    Openai,
    Anthropic,
    Gemini,
    Custom,
}

impl From<CliProvider> for ProviderId {
    fn from(v: CliProvider) -> Self {
        match v {
            CliProvider::Openai => ProviderId::OpenAi,
            CliProvider::Anthropic => ProviderId::Anthropic,
            CliProvider::Gemini => ProviderId::Gemini,
            CliProvider::Custom => ProviderId::Custom,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum CliAiStep {
    Vision,
    Translate,
    Script,
    All,
}

impl CliAiStep {
    fn includes(self, step: CliAiStep) -> bool {
        self == CliAiStep::All || self == step
    }
}

#[derive(Parser)]
#[command(name = "pipeline-cli", about = "Headless CLI runner for Comic Video Studio EN")]
struct Cli {
    /// Custom workspace root directory (defaults to Documents/ComicVideoStudio-EN)
    #[arg(long)]
    workspace: Option<PathBuf>,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Initialize workspace folders, sweep stale *.tmp files, and run SQLite migrations
    InitWorkspace,
    /// Check workspace, SQLite DB, and local paths
    Doctor,
    /// Create a new comic series
    CreateSeries {
        #[arg(long)]
        name: String,
        #[arg(long, default_value = "auto")]
        source_lang: String,
        #[arg(long, value_enum, default_value = "rtl")]
        reading_dir: CliReadingDir,
        #[arg(long, default_value = "")]
        style_prompt: String,
    },
    /// List all series in the workspace DB
    ListSeries,
    /// List the chapters of a series (id, number, title, page count)
    ListChapters {
        #[arg(long)]
        series_slug: String,
    },
    /// Import a chapter from a folder, .zip, or .cbz archive
    ImportChapter {
        #[arg(long)]
        series_slug: String,
        #[arg(long)]
        number: String,
        #[arg(long, default_value = "")]
        title: String,
        #[arg(long)]
        input: PathBuf,
    },
    /// Import a chapter from a comic webpage URL or .zip/.cbz URL
    ImportUrl {
        #[arg(long)]
        series_slug: String,
        #[arg(long)]
        number: String,
        #[arg(long, default_value = "")]
        title: String,
        #[arg(long)]
        url: String,
        #[arg(long)]
        filter: Option<String>,
        #[arg(long, default_value_t = 250)]
        min_dim: u32,
    },
    /// Run Phase 2 image pipeline (panel split + text detect + tile inpaint) for all pages in a chapter
    ProcessImages {
        #[arg(long)]
        chapter_id: String,
        /// OCR language. Default: as the app does, the series' source language when local OCR
        /// is on in its automation settings, otherwise "skip"
        #[arg(long)]
        lang: Option<String>,
        #[arg(long, default_value_t = 1024)]
        max_tile_size: u32,
    },
    /// Run Phase 3 AI pipeline (vision_scene -> translate -> script) for a chapter
    RunAi {
        #[arg(long)]
        chapter_id: String,
        /// Narration length. Default: as the app does, the chapter's own length, otherwise the
        /// series' automation setting
        #[arg(long)]
        target_minutes: Option<f32>,
        /// Which AI step to run
        #[arg(long, value_enum, default_value = "all")]
        step: CliAiStep,
        /// Only request the parts that have not succeeded yet
        #[arg(long, default_value_t = false)]
        missing_only: bool,
    },
    /// Generate YouTube metadata (title, description, tags) for a chapter and print it as JSON
    Metadata {
        #[arg(long)]
        chapter_id: String,
    },
    /// List Agent Handoff requests that have no answer yet
    HandoffStatus {
        #[arg(long)]
        dir: PathBuf,
    },
    /// Make a chapter's video exactly as the app's automatic run does, from the series' saved
    /// settings. Without --fresh it continues the chapter's last unfinished agent run. Exits
    /// with code 3 while Agent Handoff requests wait for an answer.
    Produce {
        #[arg(long)]
        chapter_id: String,
        /// Delete the chapter's derived data first and redo every step
        #[arg(long, default_value_t = false)]
        fresh: bool,
        /// Replace a script that was edited by hand
        #[arg(long, default_value_t = false)]
        confirm_overwrite: bool,
        /// Skip the Google Drive uploads the series settings would make
        #[arg(long, default_value_t = false)]
        no_upload: bool,
    },
    /// Join the videos of chapters FROM..=TO into one video per group, as the app's
    /// "Tập gộp" does. Every chapter must already have its video.
    Compile {
        #[arg(long)]
        series_slug: String,
        #[arg(long)]
        from: f64,
        #[arg(long)]
        to: f64,
        /// Chapters per video. Default: the whole range in one video
        #[arg(long)]
        step: Option<u32>,
    },
    /// Generate YouTube metadata for a compilation and print it as JSON
    CompilationMetadata {
        #[arg(long)]
        compilation_id: String,
    },
    /// Mark agent runs left running by a stopped `produce` as failed, so they can be continued.
    /// Run it only when no `produce` is running.
    RecoverAgentRuns,
    /// Run Phase 4 (TTS + Timeline + SRT + FFmpeg render) for a chapter
    Render {
        #[arg(long)]
        chapter_id: String,
        #[arg(long, default_value_t = false)]
        preview: bool,
        #[arg(long, default_value_t = false)]
        skip_tts: bool,
    },
    /// Verify a stored API key in Windows Credential Manager and list available models
    VerifyKey {
        #[arg(long, value_enum)]
        provider: CliProvider,
        #[arg(long)]
        base_url: Option<String>,
    },
    /// Inspect recent jobs (optionally filtered by chapter ID)
    Jobs {
        #[arg(long)]
        chapter: Option<String>,
    },
    /// Spawn Python worker and send a ping request
    PingWorker {
        #[arg(long, default_value = "worker/.venv/Scripts/python.exe")]
        python: PathBuf,
    },
    /// Run pipeline steps for a chapter
    Run {
        #[arg(long)]
        chapter: String,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let cli = Cli::parse();
    let root = match cli.workspace {
        Some(p) => p,
        None => Workspace::default_root()?,
    };
    let ws = Workspace::new(root);

    match cli.command {
        Commands::InitWorkspace => {
            ws.ensure_initialized()?;
            let cleaned = ws.cleanup_stale_tmp_files()?;
            let pool = connect_and_migrate(&ws.db_path()).await?;
            let recovered = recover_interrupted_jobs(&pool).await?;
            println!("Workspace ready: {}", ws.root().display());
            println!("SQLite DB ready: {}", ws.db_path().display());
            println!("Recovered interrupted jobs: {recovered}");
            println!("Cleaned stale *.tmp files: {cleaned}");
        }
        Commands::Doctor => {
            println!("Workspace root: {}", ws.root().display());
            println!("DB exists: {}", ws.db_path().exists());
            if let Ok(models_dir) = Workspace::default_models_dir() {
                println!("Models dir: {}", models_dir.display());
            }
            let ff = detect_ffmpeg_capabilities().await;
            println!(
                "FFmpeg: {} | NVENC: {} | Encoder: {}",
                ff.ffmpeg_path.unwrap_or_else(|| "NOT FOUND".into()),
                ff.has_nvenc,
                ff.recommended_encoder
            );
        }
        Commands::CreateSeries {
            name,
            source_lang,
            reading_dir,
            style_prompt,
        } => {
            ws.ensure_initialized()?;
            let pool = connect_and_migrate(&ws.db_path()).await?;
            let series =
                create_series(&pool, &name, &source_lang, reading_dir.into(), &style_prompt)
                    .await?;
            println!("{}", serde_json::to_string_pretty(&series)?);
        }
        Commands::ListSeries => {
            ws.ensure_initialized()?;
            let pool = connect_and_migrate(&ws.db_path()).await?;
            let items = list_series(&pool).await?;
            println!("{}", serde_json::to_string_pretty(&items)?);
        }
        Commands::ListChapters { series_slug } => {
            ws.ensure_initialized()?;
            let pool = connect_and_migrate(&ws.db_path()).await?;
            let series = get_series_by_slug(&pool, &series_slug)
                .await?
                .ok_or_else(|| anyhow!("Series slug not found: {series_slug}"))?;
            let chapters: Vec<_> = list_chapters_by_series(&pool, &series.id)
                .await?
                .into_iter()
                .map(|c| {
                    serde_json::json!({
                        "id": c.id,
                        "number": c.number,
                        "title": c.title,
                        "page_count": c.page_count,
                        "status": c.status,
                    })
                })
                .collect();
            println!("{}", serde_json::to_string_pretty(&chapters)?);
        }
        Commands::ImportChapter {
            series_slug,
            number,
            title,
            input,
        } => {
            ws.ensure_initialized()?;
            let pool = connect_and_migrate(&ws.db_path()).await?;
            let series = get_series_by_slug(&pool, &series_slug)
                .await?
                .ok_or_else(|| anyhow!("Series slug not found: {series_slug}"))?;
            let res = import_chapter(&pool, &ws, &series.id, &number, &title, &input).await?;
            println!(
                "Imported chapter '{}' ({}): {} pages imported, {} duplicates skipped.",
                res.chapter.number, res.chapter.id, res.imported_count, res.skipped_duplicates
            );
        }
        Commands::ImportUrl {
            series_slug,
            number,
            title,
            url,
            filter,
            min_dim,
        } => {
            ws.ensure_initialized()?;
            let pool = connect_and_migrate(&ws.db_path()).await?;
            let series = get_series_by_slug(&pool, &series_slug)
                .await?
                .ok_or_else(|| anyhow!("Series slug not found: {series_slug}"))?;
            let res = import_chapter_from_url(
                &pool,
                &ws,
                &series.id,
                &number,
                &title,
                &url,
                filter.as_deref(),
                min_dim,
            )
            .await?;
            println!(
                "Imported from URL chapter '{}' ({}): {} pages imported, {} duplicates skipped.",
                res.chapter.number, res.chapter.id, res.imported_count, res.skipped_duplicates
            );
        }
        Commands::ProcessImages {
            chapter_id,
            lang,
            max_tile_size,
        } => {
            ws.ensure_initialized()?;
            let pool = connect_and_migrate(&ws.db_path()).await?;
            let chapter = get_chapter_by_id(&pool, &chapter_id)
                .await?
                .ok_or_else(|| anyhow!("Chapter not found: {chapter_id}"))?;
            let series = get_series_by_id(&pool, &chapter.series_id)
                .await?
                .ok_or_else(|| anyhow!("Series not found: {}", chapter.series_id))?;
            let pages = list_pages(&pool, &chapter.id, ws.root()).await?;
            let engine = JobEngine::new(pool.clone(), ResourceLimits::default());
            // The same choice as the app's automatic run (automation::prepare_pages).
            let lang = lang.unwrap_or_else(|| {
                if series.project_settings.automation.local_ocr {
                    series.source_lang.clone()
                } else {
                    "skip".into()
                }
            });

            for page in pages {
                let panels =
                    split_page_panels(&pool, &ws, &engine, &page.id, series.reading_dir).await?;
                let regions = detect_page_text_ocr(&pool, &ws, &engine, &page.id, &lang).await?;
                let clean =
                    inpaint_page_clean(&pool, &ws, &engine, &page.id, false, max_tile_size).await?;
                println!(
                    "Page #{} ({}): {} panels, {} text regions, clean={}",
                    page.idx + 1,
                    page.id,
                    panels.len(),
                    regions.len(),
                    clean.clean_abs_path.unwrap_or_else(|| "none".into())
                );
            }
        }
        Commands::RunAi {
            chapter_id,
            target_minutes,
            step,
            missing_only,
        } => {
            ws.ensure_initialized()?;
            let pool = connect_and_migrate(&ws.db_path()).await?;
            let engine = JobEngine::new(pool.clone(), ResourceLimits::default());
            let mode = if missing_only {
                RunMode::MissingOnly
            } else {
                RunMode::All
            };
            let chapter = get_chapter_by_id(&pool, &chapter_id)
                .await?
                .ok_or_else(|| anyhow!("Chapter not found: {chapter_id}"))?;
            let series = get_series_by_id(&pool, &chapter.series_id)
                .await?
                .ok_or_else(|| anyhow!("Series not found: {}", chapter.series_id))?;
            // The same length as the app's automatic run (automation::produce_chapter).
            let target_minutes = target_minutes
                .or(chapter.target_minutes)
                .unwrap_or(series.project_settings.automation.target_minutes);
            let run = async {
                if step.includes(CliAiStep::Vision) {
                    let scenes =
                        run_vision_scene_chapter(&pool, &ws, &engine, &chapter_id, mode).await?;
                    println!("Step 5 vision_scene: {} panels analyzed.", scenes.len());
                }
                if step.includes(CliAiStep::Translate) {
                    let regions =
                        run_translate_chapter(&pool, &ws, &engine, &chapter_id, mode).await?;
                    println!("Step 6 translate: {} text regions total.", regions.len());
                }
                if step.includes(CliAiStep::Script) {
                    let segments = run_generate_script_chapter(
                        &pool,
                        &ws,
                        &engine,
                        &chapter_id,
                        target_minutes,
                        mode,
                    )
                    .await?;
                    let cost = get_chapter_cost_summary(&pool, &chapter_id).await?;
                    println!(
                        "Step 7 script: {} segments generated ({target_minutes} min). Chapter API cost: ${:.4} ({} calls).",
                        segments.len(),
                        cost.total_cost_usd,
                        cost.total_calls
                    );
                }
                anyhow::Ok(serde_json::json!({ "status": "succeeded" }))
            };
            stop_if_handoff_pending(Box::pin(run).await)?;
        }
        Commands::Metadata { chapter_id } => {
            ws.ensure_initialized()?;
            let pool = connect_and_migrate(&ws.db_path()).await?;
            let engine = JobEngine::new(pool.clone(), ResourceLimits::default());
            let metadata = stop_if_handoff_pending(
                generate_chapter_metadata(&pool, &engine, &chapter_id).await,
            )?;
            println!("{}", serde_json::to_string_pretty(&metadata)?);
        }
        Commands::Produce {
            chapter_id,
            fresh,
            confirm_overwrite,
            no_upload,
        } => {
            ws.ensure_initialized()?;
            let pool = connect_and_migrate(&ws.db_path()).await?;
            let engine = JobEngine::new(pool.clone(), ResourceLimits::default());
            let produced = stop_if_handoff_pending(
                // Boxed: the whole production is a large future for the main thread's stack.
                Box::pin(produce_chapter_now(
                    &pool,
                    &ws,
                    &engine,
                    &chapter_id,
                    confirm_overwrite,
                    fresh,
                    !no_upload,
                ))
                .await,
            )?;
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "status": "succeeded",
                    "result": produced,
                }))?
            );
        }
        Commands::Compile {
            series_slug,
            from,
            to,
            step,
        } => {
            ws.ensure_initialized()?;
            let pool = connect_and_migrate(&ws.db_path()).await?;
            let engine = JobEngine::new(pool.clone(), ResourceLimits::default());
            let series = get_series_by_slug(&pool, &series_slug)
                .await?
                .ok_or_else(|| anyhow!("Series slug not found: {series_slug}"))?;
            let joined =
                Box::pin(compile_now(&pool, &ws, &engine, &series.id, from, to, step)).await?;
            println!("{}", serde_json::to_string_pretty(&joined)?);
        }
        Commands::CompilationMetadata { compilation_id } => {
            ws.ensure_initialized()?;
            let pool = connect_and_migrate(&ws.db_path()).await?;
            let engine = JobEngine::new(pool.clone(), ResourceLimits::default());
            let metadata = stop_if_handoff_pending(
                generate_compilation_metadata(&pool, &engine, &compilation_id).await,
            )?;
            println!("{}", serde_json::to_string_pretty(&metadata)?);
        }
        Commands::RecoverAgentRuns => {
            ws.ensure_initialized()?;
            let pool = connect_and_migrate(&ws.db_path()).await?;
            let recovered = recover_interrupted_agent_runs(&pool).await?;
            println!("Recovered interrupted agent runs: {recovered}");
        }
        Commands::HandoffStatus { dir } => {
            let pending = pending_requests(&dir)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "pending_count": pending.len(),
                    "pending": pending,
                }))?
            );
        }
        Commands::Render {
            chapter_id,
            preview,
            skip_tts,
        } => {
            ws.ensure_initialized()?;
            let pool = connect_and_migrate(&ws.db_path()).await?;
            let engine = JobEngine::new(pool.clone(), ResourceLimits::default());
            if !skip_tts {
                let chapter = get_chapter_by_id(&pool, &chapter_id).await?
                    .ok_or_else(|| anyhow!("Chapter not found: {chapter_id}"))?;
                let series = get_series_by_id(&pool, &chapter.series_id).await?
                    .ok_or_else(|| anyhow!("Series not found: {}", chapter.series_id))?;
                let cfg = series.project_settings.tts;
                let segs = synthesize_chapter_tts(&pool, &ws, &engine, &chapter_id, &cfg).await?;
                println!("Step 8 TTS: {} audio segments ready.", segs.len());
            }
            let tl = build_chapter_timeline(&pool, &ws, &chapter_id).await?;
            println!("Step 9 Timeline: {} segments built.", tl.segments.len());
            let res = render_chapter_video(&pool, &ws, &engine, &chapter_id, preview).await?;
            println!("{}", serde_json::to_string_pretty(&res)?);
        }
        Commands::VerifyKey { provider, base_url } => {
            let res =
                verify_provider_key_and_list_models(provider.into(), base_url.as_deref(), None).await;
            println!("{}", serde_json::to_string_pretty(&res)?);
            if !res.ok {
                std::process::exit(1);
            }
        }
        Commands::Jobs { chapter } => {
            ws.ensure_initialized()?;
            let pool = connect_and_migrate(&ws.db_path()).await?;
            let jobs = list_jobs(&pool, chapter.as_deref()).await?;
            println!("{}", serde_json::to_string_pretty(&jobs)?);
        }
        Commands::PingWorker { python } => {
            let mut client = WorkerClient::spawn(&python, &["-m", "comic_worker"]).await?;
            println!(
                "Worker ready: {}",
                serde_json::to_string_pretty(&client.ready_info)?
            );
            let pong = client.ping().await?;
            println!("Ping response: {}", serde_json::to_string_pretty(&pong)?);
            client.shutdown().await?;
        }
        Commands::Run { chapter } => {
            println!("Run `pipeline-cli process-images --chapter-id {chapter}` for Phase 2 steps.");
        }
    }

    Ok(())
}

/// Exit code of a command stopped by Agent Handoff requests that wait for an answer.
const HANDOFF_PENDING_EXIT: i32 = 3;

/// With Agent Handoff on, a failure (or a warning of a finished run) may only be the visible
/// part of requests that wait for an answer: then prints them as JSON and exits with code 3.
/// Otherwise returns `result` unchanged.
fn stop_if_handoff_pending<T: serde::Serialize>(result: Result<T>) -> Result<T> {
    let Some(dir) = handoff_dir()? else {
        return result;
    };
    let pending = if dir.is_dir() {
        pending_requests(&dir)?
    } else {
        Vec::new()
    };
    if pending.is_empty() {
        return result;
    }
    let (finished, error) = match &result {
        Ok(value) => (Some(serde_json::to_value(value)?), None),
        Err(error) => (None, Some(format!("{error:#}"))),
    };
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "status": "handoff_pending",
            "dir": dir,
            "pending_count": pending.len(),
            "pending": pending,
            "error": error,
            "result": finished,
        }))?
    );
    std::process::exit(HANDOFF_PENDING_EXIT);
}
