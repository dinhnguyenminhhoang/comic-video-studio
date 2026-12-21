use pipeline_core::Workspace;
use pipeline_core::automation::{Automation, list_runs as core_list_auto_runs};
use pipeline_core::compilation::{Compilation, SeriesGrouping};
use pipeline_core::ai::pipeline::{
    RunMode, filter_non_story_panels_chapter,
    generate_chapter_metadata as core_generate_chapter_metadata,
    generate_compilation_metadata as core_generate_compilation_metadata,
    rewrite_script_segment as core_rewrite_script_segment, run_generate_script_confirmed,
    run_translate_chapter, run_vision_scene_chapter, run_vision_translate_chapter,
};
use pipeline_core::ai::verify::verify_provider_key_and_list_models;
use pipeline_core::db::{
    SqlitePool, connect_and_migrate, create_series as db_create_series,
    delete_character as db_delete_character, delete_page as db_delete_page,
    delete_script_segment as db_delete_script_segment, delete_text_region as db_delete_text_region,
    get_chapter_cost_summary, list_chapter_panels as db_list_chapter_panels,
    list_chapter_text_regions as db_list_chapter_text_regions, list_chapters_by_series,
    list_characters as db_list_characters, list_jobs as db_list_jobs, list_pages as db_list_pages,
    list_panels as db_list_panels, list_script_segments as db_list_script_segments,
    list_series as db_list_series, list_text_regions as db_list_text_regions,
    merge_text_regions as db_merge_text_regions, recover_interrupted_jobs_for,
    reorder_pages as db_reorder_pages, reorder_script_segments as db_reorder_script_segments,
    save_page_panels as db_save_page_panels, update_script_segment as db_update_script_segment,
    update_series_config as db_update_series_config,
    update_series_glossary as db_update_series_glossary,
    update_text_region as db_update_text_region,
    upsert_character_with_profile as db_upsert_character,
};
use pipeline_core::gdrive::{
    cleanup_uploaded_local_files as core_cleanup_drive_files, clear_google_drive_secrets,
    get_google_drive_status as core_get_gdrive_status,
    list_chapter_drive_uploads as core_list_chapter_drive_uploads,
    preview_uploaded_local_cleanup as core_preview_drive_cleanup, save_google_drive_secrets,
    test_google_drive_connection as core_test_gdrive,
    upload_chapter_render_to_drive as core_upload_chapter_to_drive,
    upload_chapter_shorts_to_drive as core_upload_chapter_shorts_to_drive,
};
use pipeline_core::image_ops::{
    detect_page_text_ocr, get_page_clean_info, inpaint_page_clean, save_user_mask_png,
    split_page_panels,
};
use pipeline_core::importer::import_chapter;
use pipeline_core::job::{JobEngine, ResourceLimits};
use pipeline_core::models::{
    AppSettings, AudioMode, BatchShortsDriveUploadResult, Chapter, ChapterCostSummary,
    ChapterMetadataSuggestion, CharacterProfile, CharacterRecord, DriveUploadRecord,
    FfmpegCapabilities, FilterPanelsResult, GoogleDriveCheckResult, GoogleDriveStatus,
    GoogleDriveUploadResult, ImportChapterResult, JobProgressEvent, JobRecord, LocalCleanupPreview,
    LocalCleanupResult, Page, PageCleanInfo, PanelRecord, PipelineStep, ProjectSettings,
    ProviderCheckResult, ProviderId, ReadingDirection, RenderResult, RenderShortsResult,
    ScenePanelSummary, ScriptSegmentRecord, Series, ShortsPlanDocument, ShortsSettings,
    TextRegionRecord, TimelineDocument, TtsConfig,
};
use pipeline_core::shorts::{
    delete_short_clip_video as core_delete_short_clip_video,
    load_chapter_shorts_plan as core_load_shorts_plan,
    plan_chapter_shorts as core_plan_shorts,
    render_chapter_shorts as core_render_shorts,
    save_chapter_shorts_plan as core_save_shorts_plan,
};
use pipeline_core::library;
use pipeline_core::logging::{
    DualLogWriter, clear_runtime_log as core_clear_runtime_log, log_file_path,
    read_runtime_log as core_read_runtime_log,
};
use pipeline_core::models::{
    AutoRun, BatchImportResult, BatchLocalChapterInput, BatchWebChapterInput, ChapterOverview,
    DiscoveredLocalChapter, DiscoveredWebChapter, RunnerOrigin, RuntimeLogSnapshot, SeriesTrigger,
    SeriesTriggerConfig, TriggerCheckResult,
};
use pipeline_core::render::{
    detect_ffmpeg_capabilities, render_chapter_video as core_render_video,
};
use pipeline_core::secrets::{
    KeyStatus, delete_provider_api_key, get_provider_key_status, set_provider_api_key,
};
use pipeline_core::settings::{load_settings, save_settings};
use pipeline_core::timeline::{
    build_chapter_timeline as core_build_timeline, build_srt_content, chapter_render_dir,
    load_chapter_timeline as core_load_timeline, save_chapter_timeline as core_save_timeline,
    write_chapter_srt,
};
use pipeline_core::tts::{
    preview_tts_voice as core_preview_tts_voice,
    synthesize_chapter_tts as core_synth_chapter_tts,
    synthesize_segment_tts as core_synth_segment_tts,
};
use pipeline_core::web_import::import_chapter_from_url as core_import_chapter_from_url;
use pipeline_core::workspace::sha256_hex;
use pipeline_core::youtube::auth::YoutubeStatus;
use pipeline_core::youtube::upload::{BatchShortPublishResult, YoutubeUploadResult};
use pipeline_core::youtube::{
    ChapterShortsPublishState, Privacy as YoutubePrivacy, PublishDocument, PublishState,
    ShortPublishDraftInput, YoutubePlaylist,
};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::Arc;
use tauri::ipc::Channel;
use tauri::{Manager, State};
use tauri_plugin_opener::OpenerExt;
use tokio::sync::OnceCell;
use tokio_util::sync::CancellationToken;

static APP_LOG_WRITER: std::sync::OnceLock<DualLogWriter> = std::sync::OnceLock::new();

#[derive(Clone)]
pub struct AppContext {
    pub workspace: Workspace,
    _workspace_lock: Arc<std::fs::File>,
    pub pool: SqlitePool,
    pub job_engine: JobEngine,
    pub automation: Automation,
    pub recovered_jobs: u64,
    pub cleaned_tmp_files: usize,
}

pub struct AppState {
    ctx: OnceCell<Arc<AppContext>>,
    /// The Google sign-in that is waiting for the browser, if any.
    youtube_sign_in: std::sync::Mutex<Option<CancellationToken>>,
}

impl AppState {
    pub fn new() -> Self {
        Self {
            ctx: OnceCell::new(),
            youtube_sign_in: Default::default(),
        }
    }

    pub async fn get_or_init(&self) -> Result<Arc<AppContext>, String> {
        self.ctx
            .get_or_try_init(|| async {
                let root = Workspace::default_root().map_err(|e| e.to_string())?;
                let ws = Workspace::new(&root);
                ws.ensure_initialized().map_err(|e| e.to_string())?;
                let workspace_lock = Arc::new(ws.acquire_application_lock().map_err(|e| e.to_string())?);
                if let Some(writer) = APP_LOG_WRITER.get() {
                    writer.set_log_file(log_file_path(&ws, RunnerOrigin::App));
                }
                tracing::info!(workspace = %ws.root().display(), "Comic Video Studio khởi động");
                let cleaned_tmp_files = ws.cleanup_stale_tmp_files().unwrap_or(0);
                let pool = connect_and_migrate(&ws.db_path())
                    .await
                    .map_err(|e| e.to_string())?;
                let mut recovered_jobs = recover_interrupted_jobs_for(&pool, RunnerOrigin::App)
                    .await
                    .map_err(|e| e.to_string())?;
                if !ws.has_active_agent_process() {
                    recovered_jobs += recover_interrupted_jobs_for(&pool, RunnerOrigin::Agent)
                        .await
                        .unwrap_or(0);
                }
                let settings = load_settings(&pool).await.unwrap_or_default();
                let limits = ResourceLimits::with_concurrency(settings.api_concurrency, settings.tts_concurrency);
                let job_engine = JobEngine::new(pool.clone(), limits)
                    .with_runner(RunnerOrigin::App)
                    .with_workspace(ws.clone());

                let automation = Automation::new(pool.clone(), ws.clone(), job_engine.clone());
                // Started here so that they run exactly once, after the database is ready.
                let queue = automation.clone();
                tauri::async_runtime::spawn(async move { queue.run_queue_forever().await });
                let scheduler = automation.clone();
                tauri::async_runtime::spawn(async move { scheduler.run_scheduler_forever().await });

                Ok(Arc::new(AppContext {
                    workspace: ws,
                    _workspace_lock: workspace_lock,
                    pool,
                    job_engine,
                    automation,
                    recovered_jobs,
                    cleaned_tmp_files,
                }))
            })
            .await
            .cloned()
    }
}

#[derive(Debug, Serialize)]
pub struct AppBootstrapInfo {
    pub app_version: String,
    pub workspace_root: String,
    pub models_dir: String,
    pub db_initialized: bool,
    pub recovered_jobs: u64,
    pub cleaned_tmp_files: usize,
}

#[tauri::command]
async fn get_bootstrap_info(state: State<'_, AppState>) -> Result<AppBootstrapInfo, String> {
    let ctx = state.get_or_init().await?;
    let models = Workspace::default_models_dir().map_err(|e| e.to_string())?;
    Ok(AppBootstrapInfo {
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        workspace_root: ctx.workspace.root().display().to_string(),
        models_dir: models.display().to_string(),
        db_initialized: ctx.workspace.db_path().exists(),
        recovered_jobs: ctx.recovered_jobs,
        cleaned_tmp_files: ctx.cleaned_tmp_files,
    })
}

#[tauri::command]
async fn get_settings(state: State<'_, AppState>) -> Result<AppSettings, String> {
    let ctx = state.get_or_init().await?;
    load_settings(&ctx.pool).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn update_settings(
    state: State<'_, AppState>,
    settings: AppSettings,
) -> Result<AppSettings, String> {
    let ctx = state.get_or_init().await?;
    let previous = load_settings(&ctx.pool).await.map_err(|e| e.to_string())?;
    save_settings(&ctx.pool, &settings)
        .await
        .map_err(|e| e.to_string())?;
    ctx.job_engine.apply_settings(&settings).await;
    for removed in previous.custom_providers.iter().filter(|old| {
        !settings
            .custom_providers
            .iter()
            .any(|current| current.id == old.id)
    }) {
        delete_provider_api_key(ProviderId::Custom, Some(&removed.id)).map_err(|e| {
            format!("Đã lưu cấu hình nhưng chưa xóa được key của {}: {e}", removed.name)
        })?;
    }
    Ok(settings)
}

#[tauri::command]
async fn list_api_key_statuses(state: State<'_, AppState>) -> Result<Vec<KeyStatus>, String> {
    let ctx = state.get_or_init().await?;
    let settings = load_settings(&ctx.pool).await.map_err(|e| e.to_string())?;
    let providers = [
        ProviderId::OpenAi,
        ProviderId::Anthropic,
        ProviderId::Gemini,
    ];
    let mut statuses = providers
        .into_iter()
        .map(|provider| get_provider_key_status(provider, None))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    for config in &settings.custom_providers {
        statuses.push(
            get_provider_key_status(ProviderId::Custom, Some(&config.id))
                .map_err(|e| e.to_string())?,
        );
    }
    Ok(statuses)
}

#[tauri::command]
async fn save_api_key(
    state: State<'_, AppState>,
    provider: ProviderId,
    api_key: String,
    custom_provider_id: Option<String>,
) -> Result<KeyStatus, String> {
    let ctx = state.get_or_init().await?;
    let settings = load_settings(&ctx.pool).await.map_err(|e| e.to_string())?;
    settings
        .provider_connection(provider, custom_provider_id.as_deref())
        .map_err(|e| e.to_string())?;
    if api_key.trim().is_empty() {
        delete_provider_api_key(provider, custom_provider_id.as_deref()).map_err(|e| e.to_string())?;
    } else {
        set_provider_api_key(provider, custom_provider_id.as_deref(), &api_key)
            .map_err(|e| e.to_string())?;
    }
    get_provider_key_status(provider, custom_provider_id.as_deref()).map_err(|e| e.to_string())
}

#[tauri::command]
async fn verify_provider_key(
    state: State<'_, AppState>,
    provider: ProviderId,
    custom_base_url: Option<String>,
    custom_provider_id: Option<String>,
) -> Result<ProviderCheckResult, String> {
    let ctx = state.get_or_init().await?;
    let settings = load_settings(&ctx.pool).await.map_err(|e| e.to_string())?;
    let connection = settings
        .provider_connection(provider, custom_provider_id.as_deref())
        .map_err(|e| e.to_string())?;
    let resolved_base = custom_base_url
        .filter(|s| !s.trim().is_empty())
        .or_else(|| connection.base_url.map(String::from));
    Ok(verify_provider_key_and_list_models(
        provider,
        resolved_base.as_deref(),
        connection.custom_provider_id,
    )
    .await)
}

#[tauri::command]
async fn list_series(state: State<'_, AppState>) -> Result<Vec<Series>, String> {
    let ctx = state.get_or_init().await?;
    db_list_series(&ctx.pool).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn create_series(
    state: State<'_, AppState>,
    name: String,
    source_lang: String,
    reading_dir: ReadingDirection,
    style_prompt: String,
) -> Result<Series, String> {
    let ctx = state.get_or_init().await?;
    db_create_series(&ctx.pool, &name, &source_lang, reading_dir, &style_prompt)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn update_series_config(
    state: State<'_, AppState>,
    series_id: String,
    source_lang: String,
    reading_dir: ReadingDirection,
    style_prompt: String,
) -> Result<Series, String> {
    let ctx = state.get_or_init().await?;
    db_update_series_config(
        &ctx.pool,
        &series_id,
        &source_lang,
        reading_dir,
        &style_prompt,
    )
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn save_project_settings(
    state: State<'_, AppState>,
    series_id: String,
    name: String,
    source_lang: String,
    reading_dir: ReadingDirection,
    style_prompt: String,
    audio_mode: AudioMode,
    settings: ProjectSettings,
) -> Result<Series, String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::project::save_project(
        &ctx.pool,
        &series_id,
        &name,
        &source_lang,
        reading_dir,
        &style_prompt,
        audio_mode,
        &settings,
    )
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn set_chapter_audio_mode(
    state: State<'_, AppState>,
    chapter_id: String,
    audio_mode: Option<AudioMode>,
) -> Result<Chapter, String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::project::set_chapter_audio_mode(&ctx.pool, &chapter_id, audio_mode)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn update_dialogue_delivery(
    state: State<'_, AppState>,
    chapter_id: String,
    region_id: String,
    speaker_id: Option<String>,
    emotion: String,
    text_kind: String,
) -> Result<Vec<TextRegionRecord>, String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::project::update_dialogue_delivery(
        &ctx.pool,
        &chapter_id,
        &region_id,
        speaker_id.as_deref(),
        &emotion,
        &text_kind,
    )
    .await
    .map_err(|e| e.to_string())?;
    ctx.job_engine
        .mark_downstream_stale(&chapter_id, PipelineStep::Translate)
        .await
        .map_err(|e| e.to_string())?;
    db_list_chapter_text_regions(&ctx.pool, &chapter_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn update_segment_delivery(
    state: State<'_, AppState>,
    chapter_id: String,
    segment_id: String,
    speaker_id: Option<String>,
    emotion: String,
) -> Result<Vec<ScriptSegmentRecord>, String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::project::update_segment_delivery(
        &ctx.pool,
        &chapter_id,
        &segment_id,
        speaker_id.as_deref(),
        &emotion,
    )
    .await
    .map_err(|e| e.to_string())?;
    ctx.job_engine
        .mark_downstream_stale(&chapter_id, PipelineStep::Script)
        .await
        .map_err(|e| e.to_string())?;
    db_list_script_segments(&ctx.pool, &chapter_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn list_chapters(
    state: State<'_, AppState>,
    series_id: String,
) -> Result<Vec<Chapter>, String> {
    let ctx = state.get_or_init().await?;
    list_chapters_by_series(&ctx.pool, &series_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn import_chapter_from_path(
    state: State<'_, AppState>,
    series_id: String,
    chapter_number: String,
    chapter_title: String,
    source_path: String,
) -> Result<ImportChapterResult, String> {
    let ctx = state.get_or_init().await?;
    let path = PathBuf::from(source_path);
    import_chapter(
        &ctx.pool,
        &ctx.workspace,
        &series_id,
        &chapter_number,
        &chapter_title,
        &path,
    )
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn import_chapter_from_url(
    state: State<'_, AppState>,
    series_id: String,
    chapter_number: String,
    chapter_title: String,
    url: String,
    url_filter: Option<String>,
    min_dimension: Option<u32>,
) -> Result<ImportChapterResult, String> {
    let ctx = state.get_or_init().await?;
    core_import_chapter_from_url(
        &ctx.pool,
        &ctx.workspace,
        &series_id,
        &chapter_number,
        &chapter_title,
        &url,
        url_filter.as_deref(),
        min_dimension.unwrap_or(250),
    )
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn list_chapter_pages(
    state: State<'_, AppState>,
    chapter_id: String,
) -> Result<Vec<Page>, String> {
    let ctx = state.get_or_init().await?;
    db_list_pages(&ctx.pool, &chapter_id, ctx.workspace.root())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn reorder_chapter_pages(
    state: State<'_, AppState>,
    chapter_id: String,
    ordered_page_ids: Vec<String>,
) -> Result<Vec<Page>, String> {
    let ctx = state.get_or_init().await?;
    db_reorder_pages(&ctx.pool, &chapter_id, &ordered_page_ids)
        .await
        .map_err(|e| e.to_string())?;
    db_list_pages(&ctx.pool, &chapter_id, ctx.workspace.root())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn delete_chapter_page(
    state: State<'_, AppState>,
    chapter_id: String,
    page_id: String,
) -> Result<Vec<Page>, String> {
    let ctx = state.get_or_init().await?;
    db_delete_page(&ctx.pool, &chapter_id, &page_id, ctx.workspace.root())
        .await
        .map_err(|e| e.to_string())?;
    db_list_pages(&ctx.pool, &chapter_id, ctx.workspace.root())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn crop_chapter_page(
    state: State<'_, AppState>,
    chapter_id: String,
    page_id: String,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
) -> Result<Vec<Page>, String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::image_ops::crop_page_keep_box(
        &ctx.pool,
        &ctx.workspace,
        &chapter_id,
        &page_id,
        x,
        y,
        width,
        height,
    )
    .await
    .map_err(|e| e.to_string())?;
    db_list_pages(&ctx.pool, &chapter_id, ctx.workspace.root())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cut_chapter_page_band(
    state: State<'_, AppState>,
    chapter_id: String,
    page_id: String,
    y_start: u32,
    y_end: u32,
) -> Result<Vec<Page>, String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::image_ops::cut_page_vertical_band(
        &ctx.pool,
        &ctx.workspace,
        &chapter_id,
        &page_id,
        y_start,
        y_end,
    )
    .await
    .map_err(|e| e.to_string())?;
    db_list_pages(&ctx.pool, &chapter_id, ctx.workspace.root())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn restore_chapter_page_original(
    state: State<'_, AppState>,
    chapter_id: String,
    page_id: String,
) -> Result<Vec<Page>, String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::image_ops::restore_page_original(
        &ctx.pool,
        &ctx.workspace,
        &chapter_id,
        &page_id,
    )
    .await
    .map_err(|e| e.to_string())?;
    db_list_pages(&ctx.pool, &chapter_id, ctx.workspace.root())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn has_chapter_page_backup(
    state: State<'_, AppState>,
    page_id: String,
) -> Result<bool, String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::image_ops::has_page_original_backup(&ctx.pool, &ctx.workspace, &page_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn batch_crop_chapter_pages(
    state: State<'_, AppState>,
    chapter_id: String,
    page_ids: Vec<String>,
    x_pct: f64,
    y_pct: f64,
    w_pct: f64,
    h_pct: f64,
) -> Result<Vec<Page>, String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::image_ops::batch_crop_pages_pct(
        &ctx.pool,
        &ctx.workspace,
        &chapter_id,
        &page_ids,
        x_pct,
        y_pct,
        w_pct,
        h_pct,
    )
    .await
    .map_err(|e| e.to_string())?;
    db_list_pages(&ctx.pool, &chapter_id, ctx.workspace.root())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn batch_cut_chapter_pages_band(
    state: State<'_, AppState>,
    chapter_id: String,
    page_ids: Vec<String>,
    y_start_pct: f64,
    y_end_pct: f64,
) -> Result<Vec<Page>, String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::image_ops::batch_cut_pages_band_pct(
        &ctx.pool,
        &ctx.workspace,
        &chapter_id,
        &page_ids,
        y_start_pct,
        y_end_pct,
    )
    .await
    .map_err(|e| e.to_string())?;
    db_list_pages(&ctx.pool, &chapter_id, ctx.workspace.root())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn discover_web_chapters(
    url: String,
    link_filter: Option<String>,
) -> Result<Vec<DiscoveredWebChapter>, String> {
    pipeline_core::web_import::discover_web_chapters(&url, link_filter.as_deref())
        .await
        .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
async fn batch_import_chapters_from_url(
    state: State<'_, AppState>,
    series_id: String,
    items: Vec<BatchWebChapterInput>,
    url_filter: Option<String>,
    min_dimension: Option<u32>,
) -> Result<BatchImportResult, String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::web_import::batch_import_web_chapters(
        &ctx.pool,
        &ctx.workspace,
        &series_id,
        &items,
        url_filter.as_deref(),
        min_dimension.unwrap_or(250),
    )
    .await
    .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
async fn discover_local_batch_chapters(
    parent_path: String,
) -> Result<Vec<DiscoveredLocalChapter>, String> {
    tokio::task::spawn_blocking(move || {
        pipeline_core::importer::discover_local_batch_chapters(&PathBuf::from(parent_path))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
async fn batch_import_chapters_from_path(
    state: State<'_, AppState>,
    series_id: String,
    items: Vec<BatchLocalChapterInput>,
) -> Result<BatchImportResult, String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::importer::batch_import_local_chapters(
        &ctx.pool,
        &ctx.workspace,
        &series_id,
        &items,
    )
    .await
    .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
async fn upload_compilation_to_google_drive(
    state: State<'_, AppState>,
    compilation_id: String,
) -> Result<GoogleDriveUploadResult, String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::gdrive::upload_compilation_to_drive(
        &ctx.pool,
        &ctx.workspace,
        &ctx.job_engine,
        &compilation_id,
    )
    .await
    .map_err(|e| format!("{e:#}"))
}

// --- Phase 2: Panels, OCR & Inpainting ---

#[tauri::command]
async fn list_page_panels(
    state: State<'_, AppState>,
    page_id: String,
) -> Result<Vec<PanelRecord>, String> {
    let ctx = state.get_or_init().await?;
    db_list_panels(&ctx.pool, &page_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn detect_page_panels(
    state: State<'_, AppState>,
    page_id: String,
    reading_dir: ReadingDirection,
) -> Result<Vec<PanelRecord>, String> {
    let ctx = state.get_or_init().await?;
    split_page_panels(
        &ctx.pool,
        &ctx.workspace,
        &ctx.job_engine,
        &page_id,
        reading_dir,
    )
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn save_page_panels(
    state: State<'_, AppState>,
    chapter_id: String,
    page_id: String,
    panels: Vec<PanelRecord>,
) -> Result<Vec<PanelRecord>, String> {
    let ctx = state.get_or_init().await?;
    let saved = db_save_page_panels(&ctx.pool, &page_id, &panels)
        .await
        .map_err(|e| e.to_string())?;
    let _ = ctx
        .job_engine
        .mark_downstream_stale(&chapter_id, PipelineStep::PanelSplit)
        .await;
    Ok(saved)
}

#[tauri::command]
async fn filter_non_story_panels(
    state: State<'_, AppState>,
    chapter_id: String,
) -> Result<FilterPanelsResult, String> {
    let ctx = state.get_or_init().await?;
    filter_non_story_panels_chapter(&ctx.pool, &ctx.workspace, &ctx.job_engine, &chapter_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn list_visual_decisions(
    state: State<'_, AppState>,
    chapter_id: String,
) -> Result<Vec<pipeline_core::models::VisualDecision>, String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::story::list_visual_decisions(&ctx.pool, &chapter_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn restore_visual(
    state: State<'_, AppState>,
    chapter_id: String,
    visual_id: String,
) -> Result<Vec<pipeline_core::models::VisualDecision>, String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::story::restore_visual(&ctx.pool, &chapter_id, &visual_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn exclude_visual(
    state: State<'_, AppState>,
    chapter_id: String,
    page_id: String,
    panel_id: Option<String>,
    reason: Option<String>,
) -> Result<Vec<pipeline_core::models::VisualDecision>, String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::story::exclude_visual(
        &ctx.pool,
        &chapter_id,
        &page_id,
        panel_id.as_deref(),
        reason.as_deref().unwrap_or(""),
    )
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn list_page_text_regions(
    state: State<'_, AppState>,
    page_id: String,
) -> Result<Vec<TextRegionRecord>, String> {
    let ctx = state.get_or_init().await?;
    db_list_text_regions(&ctx.pool, &page_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn detect_page_text(
    state: State<'_, AppState>,
    page_id: String,
    lang: String,
) -> Result<Vec<TextRegionRecord>, String> {
    let ctx = state.get_or_init().await?;
    detect_page_text_ocr(&ctx.pool, &ctx.workspace, &ctx.job_engine, &page_id, &lang)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn update_text_region(
    state: State<'_, AppState>,
    chapter_id: String,
    region_id: String,
    src_text: String,
    translation: Option<String>,
) -> Result<TextRegionRecord, String> {
    let ctx = state.get_or_init().await?;
    let updated = db_update_text_region(&ctx.pool, &region_id, &src_text, translation.as_deref())
        .await
        .map_err(|e| e.to_string())?;
    let _ = ctx
        .job_engine
        .mark_downstream_stale(&chapter_id, PipelineStep::TextDetectOcr)
        .await;
    Ok(updated)
}

#[tauri::command]
async fn delete_text_region(
    state: State<'_, AppState>,
    page_id: String,
    region_id: String,
) -> Result<Vec<TextRegionRecord>, String> {
    let ctx = state.get_or_init().await?;
    db_delete_text_region(&ctx.pool, &region_id)
        .await
        .map_err(|e| e.to_string())?;
    db_list_text_regions(&ctx.pool, &page_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn merge_text_regions(
    state: State<'_, AppState>,
    page_id: String,
    region_ids: Vec<String>,
) -> Result<Vec<TextRegionRecord>, String> {
    let ctx = state.get_or_init().await?;
    db_merge_text_regions(&ctx.pool, &page_id, &region_ids)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_page_clean(
    state: State<'_, AppState>,
    page_id: String,
) -> Result<PageCleanInfo, String> {
    let ctx = state.get_or_init().await?;
    get_page_clean_info(&ctx.pool, &ctx.workspace, &page_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn save_page_mask(
    state: State<'_, AppState>,
    page_id: String,
    base64_png: String,
) -> Result<PageCleanInfo, String> {
    let ctx = state.get_or_init().await?;
    save_user_mask_png(
        &ctx.pool,
        &ctx.workspace,
        &ctx.job_engine,
        &page_id,
        &base64_png,
    )
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn run_inpaint_page(
    state: State<'_, AppState>,
    page_id: String,
    use_user_mask_only: bool,
    max_tile_size: Option<u32>,
) -> Result<PageCleanInfo, String> {
    let ctx = state.get_or_init().await?;
    inpaint_page_clean(
        &ctx.pool,
        &ctx.workspace,
        &ctx.job_engine,
        &page_id,
        use_user_mask_only,
        max_tile_size.unwrap_or(1024),
    )
    .await
    .map_err(|e| e.to_string())
}

// --- Phase 3: AI Vision, Translation, Characters, Glossary, Script & Costs ---

#[tauri::command]
async fn list_characters(
    state: State<'_, AppState>,
    series_id: String,
) -> Result<Vec<CharacterRecord>, String> {
    let ctx = state.get_or_init().await?;
    db_list_characters(&ctx.pool, &series_id)
        .await
        .map_err(|e| e.to_string())
}

#[derive(serde::Serialize)]
struct StoryMemoryState {
    memories: Vec<pipeline_core::story_memory::ChapterMemory>,
    revision: i64,
}

#[tauri::command]
async fn get_story_memory(state: State<'_, AppState>, series_id: String) -> Result<StoryMemoryState, String> {
    let ctx = state.get_or_init().await?;
    let revision = pipeline_core::story_memory::get_revision(&ctx.pool, &series_id).await.map_err(|e| e.to_string())?;
    let memories = pipeline_core::story_memory::list_memories(&ctx.pool, &series_id).await.map_err(|e| e.to_string())?;
    let latest = pipeline_core::story_memory::get_revision(&ctx.pool, &series_id).await.map_err(|e| e.to_string())?;
    if latest != revision { return Err("Bộ nhớ đang thay đổi. Hãy tải lại sau khi tác vụ hoàn tất.".into()); }
    Ok(StoryMemoryState { memories, revision })
}

#[tauri::command]
async fn get_novel_plot(state: State<'_, AppState>, chapter_id: String) -> Result<String, String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::story_memory::novel_plot(&ctx.pool, &chapter_id).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn save_novel_plot(state: State<'_, AppState>, chapter_id: String, plot: String, expected_revision: i64) -> Result<(), String> {
    let ctx = state.get_or_init().await?;
    let _operation = ctx.job_engine.try_begin_chapter_operation(&chapter_id, "lưu tham khảo truyện chữ").map_err(|e| e.to_string())?;
    pipeline_core::story_memory::save_novel_plot(&ctx.pool, &chapter_id, &plot, expected_revision).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn generate_story_memory(state: State<'_, AppState>, chapter_id: String, force: bool) -> Result<pipeline_core::story_memory::ChapterMemory, String> {
    let ctx = state.get_or_init().await?;
    let _operation = ctx.job_engine.try_begin_chapter_operation(&chapter_id, "ghi Bộ nhớ truyện").map_err(|e| e.to_string())?;
    pipeline_core::story_memory::generate_memory(&ctx.pool, &ctx.workspace, &ctx.job_engine, &chapter_id, force).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn save_story_memory(state: State<'_, AppState>, chapter_id: String, document: pipeline_core::story_memory::MemoryDocument, expected_revision: i64) -> Result<pipeline_core::story_memory::ChapterMemory, String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::story_memory::save_memory(&ctx.pool, &chapter_id, &document, expected_revision).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn delete_story_memory(state: State<'_, AppState>, chapter_id: String, expected_revision: i64) -> Result<(), String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::story_memory::delete_memory(&ctx.pool, &chapter_id, expected_revision).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn merge_story_characters(state: State<'_, AppState>, series_id: String, source_id: String, target_id: String, expected_revision: i64) -> Result<CharacterRecord, String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::story_memory::merge_characters(&ctx.pool, &series_id, &source_id, &target_id, expected_revision).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn approve_stale_story_memories(state: State<'_, AppState>, series_id: String, expected_revision: i64) -> Result<u64, String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::story_memory::approve_stale_memories(&ctx.pool, &series_id, expected_revision).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn upsert_character(
    state: State<'_, AppState>,
    id: Option<String>,
    series_id: String,
    name: String,
    aliases: Vec<String>,
    description: String,
    ref_panel_ids: Vec<String>,
    profile: Option<CharacterProfile>,
) -> Result<CharacterRecord, String> {
    let ctx = state.get_or_init().await?;
    db_upsert_character(
        &ctx.pool,
        id.as_deref(),
        &series_id,
        &name,
        &aliases,
        &description,
        &ref_panel_ids,
        profile.as_ref(),
    )
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn delete_character(state: State<'_, AppState>, character_id: String) -> Result<(), String> {
    let ctx = state.get_or_init().await?;
    db_delete_character(&ctx.pool, &character_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn update_series_glossary(
    state: State<'_, AppState>,
    series_id: String,
    glossary_json: String,
) -> Result<Series, String> {
    let ctx = state.get_or_init().await?;
    db_update_series_glossary(&ctx.pool, &series_id, &glossary_json)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn list_chapter_text_regions(
    state: State<'_, AppState>,
    chapter_id: String,
) -> Result<Vec<TextRegionRecord>, String> {
    let ctx = state.get_or_init().await?;
    db_list_chapter_text_regions(&ctx.pool, &chapter_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn list_chapter_panels(
    state: State<'_, AppState>,
    chapter_id: String,
) -> Result<Vec<PanelRecord>, String> {
    let ctx = state.get_or_init().await?;
    db_list_chapter_panels(&ctx.pool, &chapter_id)
        .await
        .map_err(|e| e.to_string())
}

fn run_mode(redo_all: bool) -> RunMode {
    if redo_all {
        RunMode::All
    } else {
        RunMode::MissingOnly
    }
}

#[tauri::command]
async fn run_vision_scene(
    state: State<'_, AppState>,
    chapter_id: String,
    redo_all: bool,
) -> Result<Vec<ScenePanelSummary>, String> {
    let ctx = state.get_or_init().await?;
    let _operation = ctx.job_engine.try_begin_chapter_operation(&chapter_id, "hiểu ảnh").map_err(|e| e.to_string())?;
    run_vision_scene_chapter(
        &ctx.pool,
        &ctx.workspace,
        &ctx.job_engine,
        &chapter_id,
        run_mode(redo_all),
    )
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn run_translate(
    state: State<'_, AppState>,
    chapter_id: String,
    redo_all: bool,
) -> Result<Vec<TextRegionRecord>, String> {
    let ctx = state.get_or_init().await?;
    let _operation = ctx.job_engine.try_begin_chapter_operation(&chapter_id, "dịch thoại").map_err(|e| e.to_string())?;
    run_translate_chapter(
        &ctx.pool,
        &ctx.workspace,
        &ctx.job_engine,
        &chapter_id,
        run_mode(redo_all),
    )
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn run_vision_translate(
    state: State<'_, AppState>,
    chapter_id: String,
    redo_all: bool,
) -> Result<Vec<TextRegionRecord>, String> {
    let ctx = state.get_or_init().await?;
    let _operation = ctx.job_engine.try_begin_chapter_operation(&chapter_id, "hiểu ảnh và dịch").map_err(|e| e.to_string())?;
    run_vision_translate_chapter(
        &ctx.pool,
        &ctx.workspace,
        &ctx.job_engine,
        &chapter_id,
        run_mode(redo_all),
    )
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn list_script_segments(
    state: State<'_, AppState>,
    chapter_id: String,
) -> Result<Vec<ScriptSegmentRecord>, String> {
    let ctx = state.get_or_init().await?;
    db_list_script_segments(&ctx.pool, &chapter_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn run_generate_script(
    state: State<'_, AppState>,
    chapter_id: String,
    target_minutes: f32,
    redo_all: bool,
    confirm_mode_change: Option<bool>,
) -> Result<Vec<ScriptSegmentRecord>, String> {
    let ctx = state.get_or_init().await?;
    let _operation = ctx.job_engine.try_begin_chapter_operation(&chapter_id, "tạo kịch bản").map_err(|e| e.to_string())?;
    run_generate_script_confirmed(
        &ctx.pool,
        &ctx.workspace,
        &ctx.job_engine,
        &chapter_id,
        target_minutes,
        run_mode(redo_all),
        confirm_mode_change.unwrap_or(false),
    )
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn run_script_with_speech(
    state: State<'_, AppState>,
    chapter_id: String,
    target_minutes: f32,
    redo_all: bool,
    confirm_mode_change: Option<bool>,
    tts: TtsConfig,
) -> Result<Vec<ScriptSegmentRecord>, String> {
    let ctx = state.get_or_init().await?;
    let _operation = ctx.job_engine.try_begin_chapter_operation(&chapter_id, "tạo kịch bản và giọng đọc").map_err(|e| e.to_string())?;
    pipeline_core::flow::generate_script_with_speech(
        &ctx.pool,
        &ctx.workspace,
        &ctx.job_engine,
        &chapter_id,
        target_minutes,
        run_mode(redo_all),
        confirm_mode_change.unwrap_or(false),
        &tts,
    )
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn update_script_segment(
    state: State<'_, AppState>,
    chapter_id: String,
    segment_id: String,
    text: String,
    panel_ids: Option<Vec<String>>,
) -> Result<ScriptSegmentRecord, String> {
    let ctx = state.get_or_init().await?;
    let hash = sha256_hex(text.as_bytes());
    let updated =
        db_update_script_segment(&ctx.pool, &segment_id, &text, panel_ids.as_deref(), &hash)
            .await
            .map_err(|e| e.to_string())?;
    let _ = ctx
        .job_engine
        .mark_downstream_stale(&chapter_id, PipelineStep::Script)
        .await;
    Ok(updated)
}

#[tauri::command]
async fn rewrite_script_segment(
    state: State<'_, AppState>,
    chapter_id: String,
    segment_id: String,
    instruction: String,
) -> Result<ScriptSegmentRecord, String> {
    let ctx = state.get_or_init().await?;
    let _operation = ctx.job_engine.try_begin_chapter_operation(&chapter_id, "viết lại kịch bản").map_err(|e| e.to_string())?;
    core_rewrite_script_segment(
        &ctx.pool,
        &ctx.job_engine,
        &chapter_id,
        &segment_id,
        &instruction,
    )
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn delete_script_segment(
    state: State<'_, AppState>,
    chapter_id: String,
    segment_id: String,
) -> Result<Vec<ScriptSegmentRecord>, String> {
    let ctx = state.get_or_init().await?;
    db_delete_script_segment(&ctx.pool, &chapter_id, &segment_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn reorder_script_segments(
    state: State<'_, AppState>,
    chapter_id: String,
    ordered_ids: Vec<String>,
) -> Result<Vec<ScriptSegmentRecord>, String> {
    let ctx = state.get_or_init().await?;
    db_reorder_script_segments(&ctx.pool, &chapter_id, &ordered_ids)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_chapter_cost(
    state: State<'_, AppState>,
    chapter_id: String,
) -> Result<ChapterCostSummary, String> {
    let ctx = state.get_or_init().await?;
    get_chapter_cost_summary(&ctx.pool, &chapter_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn generate_chapter_metadata(
    state: State<'_, AppState>,
    chapter_id: String,
) -> Result<ChapterMetadataSuggestion, String> {
    let ctx = state.get_or_init().await?;
    core_generate_chapter_metadata(&ctx.pool, &ctx.job_engine, &chapter_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn generate_compilation_metadata(
    state: State<'_, AppState>,
    compilation_id: String,
) -> Result<ChapterMetadataSuggestion, String> {
    let ctx = state.get_or_init().await?;
    core_generate_compilation_metadata(&ctx.pool, &ctx.job_engine, &compilation_id)
        .await
        .map_err(|e| e.to_string())
}

// --- Phase 4: TTS, Timeline, Subtitles & FFmpeg Render ---

#[tauri::command]
async fn get_chapter_thumbnails(
    state: State<'_, AppState>,
    chapter_id: String,
) -> Result<pipeline_core::thumbnails::ThumbnailEditor, String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::thumbnails::get_chapter_thumbnails(&ctx.pool, &ctx.workspace, &chapter_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn generate_chapter_thumbnails(
    state: State<'_, AppState>,
    chapter_id: String,
    title: String,
    badge: String,
    source_ids: Vec<String>,
) -> Result<pipeline_core::thumbnails::ThumbnailSet, String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::thumbnails::generate_chapter_thumbnails(
        &ctx.pool,
        &ctx.workspace,
        &ctx.job_engine,
        &chapter_id,
        &title,
        &badge,
        &source_ids,
    )
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn select_chapter_thumbnail(
    state: State<'_, AppState>,
    chapter_id: String,
    variant_id: String,
) -> Result<pipeline_core::thumbnails::ThumbnailSet, String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::thumbnails::select_chapter_thumbnail(
        &ctx.pool,
        &ctx.workspace,
        &chapter_id,
        &variant_id,
    )
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_compilation_thumbnails(
    state: State<'_, AppState>,
    compilation_id: String,
) -> Result<pipeline_core::thumbnails::ThumbnailEditor, String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::thumbnails::get_compilation_thumbnails(
        &ctx.pool,
        &ctx.workspace,
        &compilation_id,
    )
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn generate_compilation_thumbnails(
    state: State<'_, AppState>,
    compilation_id: String,
    title: String,
    badge: String,
    source_ids: Vec<String>,
) -> Result<pipeline_core::thumbnails::ThumbnailSet, String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::thumbnails::generate_compilation_thumbnails(
        &ctx.pool,
        &ctx.workspace,
        &ctx.job_engine,
        &compilation_id,
        &title,
        &badge,
        &source_ids,
    )
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn select_compilation_thumbnail(
    state: State<'_, AppState>,
    compilation_id: String,
    variant_id: String,
) -> Result<pipeline_core::thumbnails::ThumbnailSet, String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::thumbnails::select_compilation_thumbnail(
        &ctx.pool,
        &ctx.workspace,
        &compilation_id,
        &variant_id,
    )
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_ffmpeg_capabilities() -> Result<FfmpegCapabilities, String> {
    Ok(detect_ffmpeg_capabilities().await)
}

#[tauri::command]
async fn resolve_workspace_file(
    state: State<'_, AppState>,
    rel_path: String,
) -> Result<String, String> {
    let ctx = state.get_or_init().await?;
    Ok(ctx.workspace.root().join(rel_path).display().to_string())
}

#[tauri::command]
async fn synthesize_segment_tts(
    state: State<'_, AppState>,
    chapter_id: String,
    segment_id: String,
    config: TtsConfig,
) -> Result<ScriptSegmentRecord, String> {
    let ctx = state.get_or_init().await?;
    let _operation = ctx.job_engine.try_begin_chapter_operation(&chapter_id, "tạo giọng đọc").map_err(|e| e.to_string())?;
    core_synth_segment_tts(
        &ctx.pool,
        &ctx.workspace,
        &ctx.job_engine,
        &chapter_id,
        &segment_id,
        &config,
    )
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn preview_tts_voice(
    state: State<'_, AppState>,
    config: TtsConfig,
    sample_text: Option<String>,
) -> Result<String, String> {
    let ctx = state.get_or_init().await?;
    core_preview_tts_voice(&ctx.pool, &ctx.workspace, &ctx.job_engine, &config, sample_text.as_deref())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn list_local_tts_voices(
    engine: String,
) -> Result<pipeline_core::models::LocalVoiceCatalog, String> {
    pipeline_core::tts::list_local_voice_catalog(&engine)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn synthesize_chapter_tts(
    state: State<'_, AppState>,
    chapter_id: String,
    config: TtsConfig,
) -> Result<Vec<ScriptSegmentRecord>, String> {
    let ctx = state.get_or_init().await?;
    let _operation = ctx.job_engine.try_begin_chapter_operation(&chapter_id, "tạo giọng đọc cả chương").map_err(|e| e.to_string())?;
    core_synth_chapter_tts(
        &ctx.pool,
        &ctx.workspace,
        &ctx.job_engine,
        &chapter_id,
        &config,
    )
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn build_chapter_timeline(
    state: State<'_, AppState>,
    chapter_id: String,
) -> Result<TimelineDocument, String> {
    let ctx = state.get_or_init().await?;
    core_build_timeline(&ctx.pool, &ctx.workspace, &chapter_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_chapter_timeline(
    state: State<'_, AppState>,
    chapter_id: String,
) -> Result<Option<TimelineDocument>, String> {
    let ctx = state.get_or_init().await?;
    core_load_timeline(&ctx.pool, &ctx.workspace, &chapter_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_chapter_coverage(
    state: State<'_, AppState>,
    chapter_id: String,
) -> Result<pipeline_core::models::ChapterCoverage, String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::timeline::chapter_coverage(&ctx.pool, &ctx.workspace, &chapter_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn save_chapter_timeline(
    state: State<'_, AppState>,
    timeline: TimelineDocument,
) -> Result<TimelineDocument, String> {
    let ctx = state.get_or_init().await?;
    core_save_timeline(&ctx.pool, &ctx.workspace, &timeline)
        .await
        .map_err(|e| e.to_string())?;
    Ok(timeline)
}

#[tauri::command]
async fn generate_chapter_srt(
    state: State<'_, AppState>,
    chapter_id: String,
) -> Result<String, String> {
    let ctx = state.get_or_init().await?;
    let tl = match core_load_timeline(&ctx.pool, &ctx.workspace, &chapter_id)
        .await
        .map_err(|e| e.to_string())?
    {
        Some(t) => t,
        None => core_build_timeline(&ctx.pool, &ctx.workspace, &chapter_id)
            .await
            .map_err(|e| e.to_string())?,
    };
    let render_dir = chapter_render_dir(&ctx.pool, &ctx.workspace, &chapter_id)
        .await
        .map_err(|e| e.to_string())?;
    write_chapter_srt(&render_dir, &tl).map_err(|e| e.to_string())?;
    Ok(build_srt_content(&tl))
}

#[tauri::command]
async fn render_chapter_video(
    state: State<'_, AppState>,
    chapter_id: String,
    preview_540p: bool,
) -> Result<RenderResult, String> {
    let ctx = state.get_or_init().await?;
    let _operation = ctx.job_engine.try_begin_chapter_operation(&chapter_id, "xuất video").map_err(|e| e.to_string())?;
    core_render_video(
        &ctx.pool,
        &ctx.workspace,
        &ctx.job_engine,
        &chapter_id,
        preview_540p,
    )
    .await
    .map_err(|e| e.to_string())
}

// --- Video Shorts ---

#[tauri::command]
async fn get_chapter_shorts_plan(
    state: State<'_, AppState>,
    chapter_id: String,
) -> Result<Option<ShortsPlanDocument>, String> {
    let ctx = state.get_or_init().await?;
    core_load_shorts_plan(&ctx.pool, &ctx.workspace, &chapter_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn plan_chapter_shorts(
    state: State<'_, AppState>,
    chapter_id: String,
    settings: Option<ShortsSettings>,
    force_ai: bool,
) -> Result<ShortsPlanDocument, String> {
    let ctx = state.get_or_init().await?;
    let _operation = ctx
        .job_engine
        .try_begin_chapter_operation(&chapter_id, "phân tích Video Short")
        .map_err(|e| e.to_string())?;
    core_plan_shorts(
        &ctx.pool,
        &ctx.workspace,
        &ctx.job_engine,
        &chapter_id,
        settings,
        force_ai,
    )
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn save_chapter_shorts_plan(
    state: State<'_, AppState>,
    plan: ShortsPlanDocument,
) -> Result<ShortsPlanDocument, String> {
    let ctx = state.get_or_init().await?;
    core_save_shorts_plan(&ctx.pool, &ctx.workspace, &plan)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn render_chapter_shorts(
    state: State<'_, AppState>,
    chapter_id: String,
    clip_ids: Option<Vec<String>>,
) -> Result<RenderShortsResult, String> {
    let ctx = state.get_or_init().await?;
    let _operation = ctx
        .job_engine
        .try_begin_chapter_operation(&chapter_id, "xuất Video Short")
        .map_err(|e| e.to_string())?;
    core_render_shorts(
        &ctx.pool,
        &ctx.workspace,
        &ctx.job_engine,
        &chapter_id,
        clip_ids,
    )
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn delete_short_clip_video(
    state: State<'_, AppState>,
    chapter_id: String,
    clip_id: String,
) -> Result<ShortsPlanDocument, String> {
    let ctx = state.get_or_init().await?;
    core_delete_short_clip_video(&ctx.pool, &ctx.workspace, &chapter_id, &clip_id)
        .await
        .map_err(|e| e.to_string())
}

// --- Google Drive Storage ---

#[tauri::command]
async fn get_google_drive_status(state: State<'_, AppState>) -> Result<GoogleDriveStatus, String> {
    let ctx = state.get_or_init().await?;
    core_get_gdrive_status(&ctx.pool, &ctx.workspace)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn save_google_drive_credentials(
    state: State<'_, AppState>,
    client_id: Option<String>,
    client_secret: Option<String>,
    refresh_token: Option<String>,
) -> Result<GoogleDriveStatus, String> {
    save_google_drive_secrets(
        client_id.as_deref(),
        client_secret.as_deref(),
        refresh_token.as_deref(),
    )
    .map_err(|e| e.to_string())?;
    let ctx = state.get_or_init().await?;
    core_get_gdrive_status(&ctx.pool, &ctx.workspace)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn clear_google_drive_credentials(
    state: State<'_, AppState>,
) -> Result<GoogleDriveStatus, String> {
    clear_google_drive_secrets().map_err(|e| e.to_string())?;
    let ctx = state.get_or_init().await?;
    core_get_gdrive_status(&ctx.pool, &ctx.workspace)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn test_google_drive_connection(
    state: State<'_, AppState>,
) -> Result<GoogleDriveCheckResult, String> {
    let ctx = state.get_or_init().await?;
    Ok(core_test_gdrive(&ctx.pool, &ctx.workspace).await)
}

#[tauri::command]
async fn upload_chapter_to_google_drive(
    state: State<'_, AppState>,
    chapter_id: String,
    preview_540p: bool,
    file_path: Option<String>,
) -> Result<GoogleDriveUploadResult, String> {
    let ctx = state.get_or_init().await?;
    core_upload_chapter_to_drive(
        &ctx.pool,
        &ctx.workspace,
        &ctx.job_engine,
        &chapter_id,
        preview_540p,
        file_path.as_deref(),
    )
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn upload_chapter_shorts_to_drive(
    state: State<'_, AppState>,
    chapter_id: String,
    clip_ids: Option<Vec<String>>,
    delete_local_override: Option<bool>,
) -> Result<BatchShortsDriveUploadResult, String> {
    let ctx = state.get_or_init().await?;
    core_upload_chapter_shorts_to_drive(
        &ctx.pool,
        &ctx.workspace,
        &ctx.job_engine,
        &chapter_id,
        clip_ids,
        delete_local_override,
    )
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn list_chapter_drive_uploads(
    state: State<'_, AppState>,
    chapter_id: String,
) -> Result<Vec<DriveUploadRecord>, String> {
    let ctx = state.get_or_init().await?;
    core_list_chapter_drive_uploads(&ctx.pool, &chapter_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn preview_uploaded_local_cleanup(
    state: State<'_, AppState>,
    chapter_id: Option<String>,
    include_render_cache: Option<bool>,
    include_unuploaded: Option<bool>,
) -> Result<LocalCleanupPreview, String> {
    let ctx = state.get_or_init().await?;
    core_preview_drive_cleanup(
        &ctx.pool,
        &ctx.workspace,
        chapter_id.as_deref(),
        include_render_cache.unwrap_or(true),
        include_unuploaded.unwrap_or(false),
    )
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cleanup_uploaded_local_files(
    state: State<'_, AppState>,
    chapter_id: Option<String>,
    include_render_cache: Option<bool>,
    kind_filter: Option<String>,
    include_unuploaded: Option<bool>,
) -> Result<LocalCleanupResult, String> {
    let ctx = state.get_or_init().await?;
    core_cleanup_drive_files(
        &ctx.pool,
        &ctx.workspace,
        chapter_id.as_deref(),
        include_render_cache.unwrap_or(true),
        kind_filter.as_deref(),
        include_unuploaded.unwrap_or(false),
    )
    .await
    .map_err(|e| e.to_string())
}

// --- YouTube publishing ---

#[tauri::command]
async fn get_youtube_status(state: State<'_, AppState>) -> Result<YoutubeStatus, String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::youtube::auth::get_youtube_status(&ctx.pool)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn save_youtube_client(
    state: State<'_, AppState>,
    client_id: String,
    client_secret: String,
) -> Result<YoutubeStatus, String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::youtube::auth::save_youtube_client(&ctx.pool, &client_id, &client_secret)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn connect_youtube(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<YoutubeStatus, String> {
    let ctx = state.get_or_init().await?;
    let cancel = CancellationToken::new();
    // Starting again abandons a sign-in whose browser tab was closed.
    if let Some(previous) = state.youtube_sign_in.lock().unwrap().replace(cancel.clone()) {
        previous.cancel();
    }
    pipeline_core::youtube::auth::connect_youtube(
        &ctx.pool,
        |url| Ok(app.opener().open_url(url, None::<&str>)?),
        &cancel,
    )
    .await
    .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
fn cancel_youtube_connect(state: State<'_, AppState>) {
    if let Some(cancel) = state.youtube_sign_in.lock().unwrap().take() {
        cancel.cancel();
    }
}

#[tauri::command]
async fn disconnect_youtube(state: State<'_, AppState>) -> Result<YoutubeStatus, String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::youtube::auth::disconnect_youtube(&ctx.pool)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_youtube_publish_state(
    state: State<'_, AppState>,
    chapter_id: String,
) -> Result<PublishState, String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::youtube::get_publish_state(&ctx.pool, &ctx.workspace, &chapter_id)
        .await
        .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
async fn save_youtube_publish_document(
    state: State<'_, AppState>,
    chapter_id: String,
    document: PublishDocument,
) -> Result<(), String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::youtube::save_publish_document(
        &ctx.pool,
        &ctx.workspace,
        &chapter_id,
        &document,
    )
    .await
    .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
async fn publish_chapter_to_youtube(
    state: State<'_, AppState>,
    chapter_id: String,
    allow_duplicate: bool,
) -> Result<YoutubeUploadResult, String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::youtube::upload::publish_chapter(
        &ctx.pool,
        &ctx.workspace,
        &ctx.job_engine,
        &chapter_id,
        allow_duplicate,
    )
    .await
    .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
async fn set_youtube_thumbnail(
    state: State<'_, AppState>,
    chapter_id: String,
    video_id: String,
) -> Result<(), String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::youtube::upload::set_video_thumbnail(
        &ctx.pool,
        &ctx.workspace,
        &chapter_id,
        &video_id,
    )
    .await
    .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
async fn get_compilation_youtube_publish_state(
    state: State<'_, AppState>,
    compilation_id: String,
) -> Result<PublishState, String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::youtube::get_compilation_publish_state(
        &ctx.pool,
        &ctx.workspace,
        &compilation_id,
    )
    .await
    .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
async fn save_compilation_youtube_publish_document(
    state: State<'_, AppState>,
    compilation_id: String,
    document: PublishDocument,
) -> Result<(), String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::youtube::save_compilation_publish_document(
        &ctx.pool,
        &ctx.workspace,
        &compilation_id,
        &document,
    )
    .await
    .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
async fn publish_compilation_to_youtube(
    state: State<'_, AppState>,
    compilation_id: String,
    allow_duplicate: bool,
) -> Result<YoutubeUploadResult, String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::youtube::upload::publish_compilation(
        &ctx.pool,
        &ctx.workspace,
        &ctx.job_engine,
        &compilation_id,
        allow_duplicate,
    )
    .await
    .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
async fn set_compilation_youtube_thumbnail(
    state: State<'_, AppState>,
    compilation_id: String,
    video_id: String,
) -> Result<(), String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::youtube::upload::set_compilation_thumbnail(
        &ctx.pool,
        &ctx.workspace,
        &compilation_id,
        &video_id,
    )
    .await
    .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
async fn get_chapter_shorts_youtube_publish_state(
    state: State<'_, AppState>,
    chapter_id: String,
) -> Result<ChapterShortsPublishState, String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::youtube::get_chapter_shorts_publish_state(
        &ctx.pool,
        &ctx.workspace,
        &chapter_id,
    )
    .await
    .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
async fn save_short_youtube_publish_document(
    state: State<'_, AppState>,
    chapter_id: String,
    clip_id: String,
    document: PublishDocument,
) -> Result<(), String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::youtube::save_short_publish_document(
        &ctx.pool,
        &ctx.workspace,
        &chapter_id,
        &clip_id,
        &document,
    )
    .await
    .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
async fn save_chapter_shorts_youtube_publish_documents(
    state: State<'_, AppState>,
    chapter_id: String,
    drafts: Vec<ShortPublishDraftInput>,
) -> Result<(), String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::youtube::save_chapter_shorts_publish_documents(
        &ctx.pool,
        &ctx.workspace,
        &chapter_id,
        &drafts,
    )
    .await
    .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
async fn publish_short_to_youtube(
    state: State<'_, AppState>,
    chapter_id: String,
    clip_id: String,
    allow_duplicate: bool,
) -> Result<YoutubeUploadResult, String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::youtube::upload::publish_short(
        &ctx.pool,
        &ctx.workspace,
        &ctx.job_engine,
        &chapter_id,
        &clip_id,
        allow_duplicate,
    )
    .await
    .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
async fn publish_chapter_shorts_to_youtube(
    state: State<'_, AppState>,
    chapter_id: String,
    clip_ids: Vec<String>,
    allow_duplicate: bool,
) -> Result<BatchShortPublishResult, String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::youtube::upload::publish_shorts_batch(
        &ctx.pool,
        &ctx.workspace,
        &ctx.job_engine,
        &chapter_id,
        &clip_ids,
        allow_duplicate,
    )
    .await
    .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
async fn list_youtube_playlists(
    state: State<'_, AppState>,
) -> Result<Vec<YoutubePlaylist>, String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::youtube::upload::list_playlists(&ctx.pool)
        .await
        .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
async fn create_youtube_playlist(
    state: State<'_, AppState>,
    title: String,
    description: Option<String>,
    privacy: Option<YoutubePrivacy>,
) -> Result<YoutubePlaylist, String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::youtube::upload::create_playlist(
        &ctx.pool,
        &title,
        description.as_deref().unwrap_or(""),
        privacy.unwrap_or(YoutubePrivacy::Public),
    )
    .await
    .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
async fn add_youtube_video_to_playlist(
    state: State<'_, AppState>,
    playlist_id: String,
    video_id: String,
) -> Result<(), String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::youtube::upload::add_video_to_playlist(&ctx.pool, &playlist_id, &video_id)
        .await
        .map_err(|e| format!("{e:#}"))
}

// --- Automation: scheduled chapter checks and end-to-end production ---

#[tauri::command]
async fn get_series_trigger(
    state: State<'_, AppState>,
    series_id: String,
) -> Result<Option<SeriesTrigger>, String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::trigger::get_trigger(&ctx.pool, &series_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn save_series_trigger(
    state: State<'_, AppState>,
    config: SeriesTriggerConfig,
    grouping: SeriesGrouping,
) -> Result<SeriesTrigger, String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::compilation::save_follow_settings(&ctx.pool, &config, &grouping)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_series_grouping(
    state: State<'_, AppState>,
    series_id: String,
) -> Result<SeriesGrouping, String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::compilation::get_grouping(&ctx.pool, &series_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn list_compilations(state: State<'_, AppState>) -> Result<Vec<Compilation>, String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::compilation::list_compilations(&ctx.pool, &ctx.workspace)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn create_compilations(
    state: State<'_, AppState>,
    series_id: String,
    from: f64,
    to: f64,
    step: Option<u32>,
) -> Result<Vec<Compilation>, String> {
    let ctx = state.get_or_init().await?;
    ctx.automation
        .create_compilations(&series_id, from, to, step)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn retry_compilation(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let ctx = state.get_or_init().await?;
    ctx.automation
        .retry_compilation(&id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cancel_compilation(state: State<'_, AppState>, id: String) -> Result<bool, String> {
    let ctx = state.get_or_init().await?;
    ctx.automation
        .cancel_compilation(&id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn delete_compilation(
    state: State<'_, AppState>,
    id: String,
) -> Result<Option<String>, String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::compilation::delete(&ctx.pool, &ctx.workspace, &id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn check_series_trigger(
    state: State<'_, AppState>,
    series_id: String,
) -> Result<TriggerCheckResult, String> {
    let ctx = state.get_or_init().await?;
    ctx.automation
        .check_series(&series_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn start_auto_run(
    state: State<'_, AppState>,
    chapter_id: String,
    confirm_overwrite: bool,
    fresh_rebuild: Option<bool>,
) -> Result<AutoRun, String> {
    let ctx = state.get_or_init().await?;
    ctx.automation
        .start_run_with_options(&chapter_id, confirm_overwrite, fresh_rebuild.unwrap_or(false))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn list_auto_runs(state: State<'_, AppState>) -> Result<Vec<AutoRun>, String> {
    let ctx = state.get_or_init().await?;
    core_list_auto_runs(&ctx.pool, 100)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cancel_auto_run(state: State<'_, AppState>, run_id: String) -> Result<bool, String> {
    let ctx = state.get_or_init().await?;
    ctx.automation
        .cancel_run(&run_id)
        .await
        .map_err(|e| e.to_string())
}

// --- Library: overview, rename and delete ---

#[tauri::command]
async fn get_series_overview(
    state: State<'_, AppState>,
    series_id: String,
) -> Result<Vec<ChapterOverview>, String> {
    let ctx = state.get_or_init().await?;
    library::series_overview(&ctx.pool, &ctx.workspace, &series_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_chapter_folder(
    state: State<'_, AppState>,
    chapter_id: String,
) -> Result<String, String> {
    let ctx = state.get_or_init().await?;
    library::chapter_folder(&ctx.pool, &ctx.workspace, &chapter_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn update_chapter(
    state: State<'_, AppState>,
    chapter_id: String,
    number: String,
    title: String,
) -> Result<Chapter, String> {
    let ctx = state.get_or_init().await?;
    ctx.automation
        .update_chapter(&chapter_id, &number, &title)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn delete_chapter(
    state: State<'_, AppState>,
    chapter_id: String,
) -> Result<Vec<String>, String> {
    let ctx = state.get_or_init().await?;
    ctx.automation
        .delete_chapter(&chapter_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn delete_series(
    state: State<'_, AppState>,
    series_id: String,
) -> Result<Vec<String>, String> {
    let ctx = state.get_or_init().await?;
    ctx.automation
        .delete_series(&series_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn delete_chapter_video(
    state: State<'_, AppState>,
    chapter_id: String,
    preview_540p: bool,
) -> Result<(), String> {
    let ctx = state.get_or_init().await?;
    library::delete_chapter_video(&ctx.pool, &ctx.workspace, &chapter_id, preview_540p)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn delete_auto_runs(
    state: State<'_, AppState>,
    run_id: Option<String>,
    runner: Option<RunnerOrigin>,
) -> Result<u64, String> {
    let ctx = state.get_or_init().await?;
    library::delete_finished_runs(&ctx.pool, run_id.as_deref(), runner)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn delete_series_trigger(
    state: State<'_, AppState>,
    series_id: String,
) -> Result<(), String> {
    let ctx = state.get_or_init().await?;
    pipeline_core::trigger::delete_trigger(&ctx.pool, &series_id)
        .await
        .map_err(|e| e.to_string())
}

// --- Jobs & Logs ---

#[tauri::command]
async fn list_jobs(
    state: State<'_, AppState>,
    chapter_id: Option<String>,
    runner: Option<RunnerOrigin>,
) -> Result<Vec<JobRecord>, String> {
    let ctx = state.get_or_init().await?;
    db_list_jobs(&ctx.pool, chapter_id.as_deref(), runner)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn read_runtime_log(
    state: State<'_, AppState>,
    runner: RunnerOrigin,
    max_lines: Option<usize>,
) -> Result<RuntimeLogSnapshot, String> {
    let ctx = state.get_or_init().await?;
    core_read_runtime_log(&ctx.workspace, runner, max_lines.unwrap_or(300))
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn clear_runtime_log(
    state: State<'_, AppState>,
    runner: RunnerOrigin,
) -> Result<(), String> {
    let ctx = state.get_or_init().await?;
    core_clear_runtime_log(&ctx.workspace, runner).map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_agent_activity(state: State<'_, AppState>) -> Result<bool, String> {
    let ctx = state.get_or_init().await?;
    Ok(ctx.workspace.has_active_agent_process())
}

#[tauri::command]
async fn cancel_job(state: State<'_, AppState>, job_id: String) -> Result<bool, String> {
    let ctx = state.get_or_init().await?;
    ctx.job_engine
        .cancel_job(&job_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn retry_job(state: State<'_, AppState>, job_id: String) -> Result<bool, String> {
    let ctx = state.get_or_init().await?;
    ctx.job_engine
        .retry_job(&job_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn subscribe_jobs(
    state: State<'_, AppState>,
    on_event: Channel<JobProgressEvent>,
) -> Result<(), String> {
    let ctx = state.get_or_init().await?;
    let mut rx = ctx.job_engine.subscribe();
    tauri::async_runtime::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(evt) => {
                    if on_event.send(evt).is_err() {
                        break;
                    }
                }
                // Parallel jobs can outrun a slow UI; skipped events must not end the feed.
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let log_writer = APP_LOG_WRITER
        .get_or_init(|| DualLogWriter::new(cfg!(debug_assertions)))
        .clone();
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_writer(move || log_writer.clone())
        .try_init();

    tauri::Builder::default()
        .manage(AppState::new())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_shell::init())
        .setup(|app| {
            // Scheduled checks must start even if no screen asks for data.
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                if let Err(error) = handle.state::<AppState>().get_or_init().await {
                    tracing::error!("Could not initialize the application core: {error}");
                }
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_bootstrap_info,
            get_settings,
            update_settings,
            list_api_key_statuses,
            save_api_key,
            verify_provider_key,
            list_series,
            create_series,
            update_series_config,
            save_project_settings,
            set_chapter_audio_mode,
            update_dialogue_delivery,
            update_segment_delivery,
            list_chapters,
            import_chapter_from_path,
            import_chapter_from_url,
            list_chapter_pages,
            reorder_chapter_pages,
            delete_chapter_page,
            crop_chapter_page,
            cut_chapter_page_band,
            restore_chapter_page_original,
            has_chapter_page_backup,
            batch_crop_chapter_pages,
            batch_cut_chapter_pages_band,
            discover_web_chapters,
            batch_import_chapters_from_url,
            discover_local_batch_chapters,
            batch_import_chapters_from_path,
            upload_compilation_to_google_drive,
            list_page_panels,
            detect_page_panels,
            save_page_panels,
            filter_non_story_panels,
            list_visual_decisions,
            restore_visual,
            exclude_visual,
            list_page_text_regions,
            detect_page_text,
            update_text_region,
            delete_text_region,
            merge_text_regions,
            get_page_clean,
            save_page_mask,
            run_inpaint_page,
            list_characters,
            get_story_memory,
            get_novel_plot,
            save_novel_plot,
            generate_story_memory,
            save_story_memory,
            delete_story_memory,
            merge_story_characters,
            approve_stale_story_memories,
            upsert_character,
            delete_character,
            update_series_glossary,
            list_chapter_text_regions,
            list_chapter_panels,
            run_vision_scene,
            run_translate,
            run_vision_translate,
            list_script_segments,
            run_generate_script,
            run_script_with_speech,
            update_script_segment,
            rewrite_script_segment,
            delete_script_segment,
            reorder_script_segments,
            get_chapter_cost,
            generate_chapter_metadata,
            generate_compilation_metadata,
            get_chapter_thumbnails,
            generate_chapter_thumbnails,
            select_chapter_thumbnail,
            get_compilation_thumbnails,
            generate_compilation_thumbnails,
            select_compilation_thumbnail,
            get_ffmpeg_capabilities,
            resolve_workspace_file,
            synthesize_segment_tts,
            preview_tts_voice,
            list_local_tts_voices,
            synthesize_chapter_tts,
            build_chapter_timeline,
            get_chapter_timeline,
            save_chapter_timeline,
            get_chapter_coverage,
            generate_chapter_srt,
            render_chapter_video,
            get_chapter_shorts_plan,
            plan_chapter_shorts,
            save_chapter_shorts_plan,
            render_chapter_shorts,
            delete_short_clip_video,
            get_google_drive_status,
            save_google_drive_credentials,
            clear_google_drive_credentials,
            test_google_drive_connection,
            upload_chapter_to_google_drive,
            upload_chapter_shorts_to_drive,
            list_chapter_drive_uploads,
            preview_uploaded_local_cleanup,
            cleanup_uploaded_local_files,
            get_youtube_status,
            save_youtube_client,
            connect_youtube,
            cancel_youtube_connect,
            disconnect_youtube,
            get_youtube_publish_state,
            save_youtube_publish_document,
            publish_chapter_to_youtube,
            set_youtube_thumbnail,
            get_compilation_youtube_publish_state,
            save_compilation_youtube_publish_document,
            publish_compilation_to_youtube,
            set_compilation_youtube_thumbnail,
            get_chapter_shorts_youtube_publish_state,
            save_short_youtube_publish_document,
            save_chapter_shorts_youtube_publish_documents,
            publish_short_to_youtube,
            publish_chapter_shorts_to_youtube,
            list_youtube_playlists,
            create_youtube_playlist,
            add_youtube_video_to_playlist,
            list_jobs,
            read_runtime_log,
            clear_runtime_log,
            get_agent_activity,
            cancel_job,
            retry_job,
            subscribe_jobs,
            get_series_trigger,
            save_series_trigger,
            check_series_trigger,
            start_auto_run,
            list_auto_runs,
            cancel_auto_run,
            get_series_overview,
            get_chapter_folder,
            update_chapter,
            delete_chapter,
            delete_series,
            delete_chapter_video,
            delete_auto_runs,
            delete_series_trigger,
            get_series_grouping,
            list_compilations,
            create_compilations,
            retry_compilation,
            cancel_compilation,
            delete_compilation,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
