use anyhow::{anyhow, Result};
use clap::{Parser, Subcommand, ValueEnum};
use pipeline_core::ai::verify::verify_provider_key_and_list_models;
use pipeline_core::db::{
    connect_and_migrate, create_series, get_series_by_slug, list_jobs, list_series,
    recover_interrupted_jobs,
};
use pipeline_core::importer::import_chapter;
use pipeline_core::models::{ProviderId, ReadingDirection};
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
}

impl From<CliProvider> for ProviderId {
    fn from(v: CliProvider) -> Self {
        match v {
            CliProvider::Openai => ProviderId::OpenAi,
            CliProvider::Anthropic => ProviderId::Anthropic,
            CliProvider::Gemini => ProviderId::Gemini,
        }
    }
}

#[derive(Parser)]
#[command(name = "pipeline-cli", about = "Headless CLI runner for Comic Video Studio")]
struct Cli {
    /// Custom workspace root directory (defaults to Documents/ComicVideoStudio)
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
    /// Verify a stored API key in Windows Credential Manager and list available models
    VerifyKey {
        #[arg(long, value_enum)]
        provider: CliProvider,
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
    /// Run pipeline steps for a chapter (Phase 2+ execution)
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
        Commands::VerifyKey { provider } => {
            let res = verify_provider_key_and_list_models(provider.into()).await;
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
            println!("Chapter '{chapter}' pipeline execution ready for Phase 2–4 step wiring.");
        }
    }

    Ok(())
}
