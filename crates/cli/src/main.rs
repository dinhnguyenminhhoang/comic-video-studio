use anyhow::{anyhow, Result};
use clap::{Parser, Subcommand, ValueEnum};
use pipeline_core::ai::pipeline::{
    run_generate_script_chapter, run_translate_chapter, run_vision_scene_chapter, RunMode,
};
use pipeline_core::ai::verify::verify_provider_key_and_list_models;
use pipeline_core::db::{
    connect_and_migrate, create_series, get_chapter_by_id, get_chapter_cost_summary,
    get_series_by_id, get_series_by_slug, list_jobs, list_pages, list_series,
    recover_interrupted_jobs,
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
        #[arg(long, default_value = "auto")]
        lang: String,
        #[arg(long, default_value_t = 1024)]
        max_tile_size: u32,
    },
    /// Run Phase 3 AI pipeline (vision_scene -> translate -> script) for a chapter
    RunAi {
        #[arg(long)]
        chapter_id: String,
        #[arg(long, default_value_t = 5.0)]
        target_minutes: f32,
    },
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
        } => {
            ws.ensure_initialized()?;
            let pool = connect_and_migrate(&ws.db_path()).await?;
            let engine = JobEngine::new(pool.clone(), ResourceLimits::default());
            let scenes =
                run_vision_scene_chapter(&pool, &ws, &engine, &chapter_id, RunMode::All)
                    .await?;
            println!("Step 5 vision_scene: {} panels analyzed.", scenes.len());
            let regions =
                run_translate_chapter(&pool, &ws, &engine, &chapter_id, RunMode::All).await?;
            println!("Step 6 translate: {} text regions total.", regions.len());
            let segments = run_generate_script_chapter(
                &pool,
                &ws,
                &engine,
                &chapter_id,
                target_minutes,
                RunMode::All,
            )
            .await?;
            let cost = get_chapter_cost_summary(&pool, &chapter_id).await?;
            println!(
                "Step 7 script: {} segments generated. Chapter API cost: ${:.4} ({} calls).",
                segments.len(),
                cost.total_cost_usd,
                cost.total_calls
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
