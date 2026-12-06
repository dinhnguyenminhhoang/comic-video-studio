//! The shared set of visuals used by translation, scripts and video rendering.
use crate::Workspace;
use crate::ai::batch::assign_region_panel;
use crate::db::{self, SqlitePool};
use crate::models::{Page, PanelRecord, TextRegionRecord, VisualDecision};
use anyhow::{Result, ensure};
use sqlx::Row;
use std::collections::HashSet;

pub struct StoryMaterial {
    pub pages: Vec<Page>,
    pub panels: Vec<PanelRecord>,
    pub regions: Vec<TextRegionRecord>,
    pub decisions: Vec<VisualDecision>,
}

pub async fn list_visual_decisions(
    pool: &SqlitePool,
    chapter_id: &str,
) -> Result<Vec<VisualDecision>> {
    let rows = sqlx::query("SELECT visual_id, page_id, panel_id, excluded, manual, reason FROM visual_decisions WHERE chapter_id = ? ORDER BY rowid")
        .bind(chapter_id).fetch_all(pool).await?;
    Ok(rows
        .into_iter()
        .map(|r| VisualDecision {
            visual_id: r.get("visual_id"),
            page_id: r.get("page_id"),
            panel_id: r.get("panel_id"),
            excluded: r.get::<i64, _>("excluded") != 0,
            manual: r.get::<i64, _>("manual") != 0,
            reason: r.get("reason"),
        })
        .collect())
}

pub async fn save_visual_decisions(
    pool: &SqlitePool,
    chapter_id: &str,
    decisions: &[VisualDecision],
) -> Result<bool> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let mut changed = false;
    for decision in decisions {
        ensure!(
            decision.visual_id == decision.panel_id.as_deref().unwrap_or(&decision.page_id),
            "ID khung cần lọc không hợp lệ."
        );
        let valid: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM pages p WHERE p.id = ? AND p.chapter_id = ? AND (? IS NULL OR EXISTS (SELECT 1 FROM panels pa WHERE pa.id = ? AND pa.page_id = p.id))")
            .bind(&decision.page_id).bind(chapter_id).bind(&decision.panel_id).bind(&decision.panel_id).fetch_one(&mut *tx).await?;
        ensure!(valid == 1, "Khung cần lọc không thuộc chương.");
        let existing: Option<(i64, i64)> =
            sqlx::query_as("SELECT excluded, manual FROM visual_decisions WHERE visual_id = ?")
                .bind(&decision.visual_id)
                .fetch_optional(&mut *tx)
                .await?;
        if existing.is_some_and(|(_, manual)| manual != 0) && !decision.manual {
            continue;
        }
        let was_excluded = existing.is_some_and(|(excluded, _)| excluded != 0);
        changed |= was_excluded != decision.excluded;
        sqlx::query("INSERT INTO visual_decisions (visual_id, chapter_id, page_id, panel_id, excluded, manual, reason) VALUES (?, ?, ?, ?, ?, ?, ?) ON CONFLICT(visual_id) DO UPDATE SET excluded = excluded.excluded, manual = excluded.manual, reason = excluded.reason")
            .bind(&decision.visual_id).bind(chapter_id).bind(&decision.page_id).bind(&decision.panel_id)
            .bind(decision.excluded).bind(decision.manual).bind(&decision.reason).execute(&mut *tx).await?;
    }
    if changed {
        sqlx::query("UPDATE chapters SET story_revision = story_revision + 1, updated_at = datetime('now') WHERE id = ?")
            .bind(chapter_id).execute(&mut *tx).await?;
        sqlx::query("UPDATE jobs SET status = 'stale' WHERE chapter_id = ? AND status = 'succeeded' AND step IN ('translate', 'script', 'tts', 'timeline_render', 'publish_youtube')")
            .bind(chapter_id).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(changed)
}

pub async fn restore_visual(
    pool: &SqlitePool,
    chapter_id: &str,
    visual_id: &str,
) -> Result<Vec<VisualDecision>> {
    let mut decisions = list_visual_decisions(pool, chapter_id).await?;
    let decision = decisions
        .iter_mut()
        .find(|d| d.visual_id == visual_id)
        .ok_or_else(|| anyhow::anyhow!("Không tìm thấy khung đã bỏ."))?;
    decision.excluded = false;
    decision.manual = true;
    decision.reason = "Người dùng giữ lại khung này".into();
    save_visual_decisions(pool, chapter_id, std::slice::from_ref(decision)).await?;
    list_visual_decisions(pool, chapter_id).await
}

pub async fn exclude_visual(
    pool: &SqlitePool,
    chapter_id: &str,
    page_id: &str,
    panel_id: Option<&str>,
    reason: &str,
) -> Result<Vec<VisualDecision>> {
    let visual_id = panel_id.unwrap_or(page_id).to_string();
    let decision = VisualDecision {
        visual_id,
        page_id: page_id.to_string(),
        panel_id: panel_id.map(str::to_string),
        excluded: true,
        manual: true,
        reason: if reason.trim().is_empty() {
            "Người dùng bỏ khỏi nội dung và video".into()
        } else {
            reason.trim().to_string()
        },
    };
    save_visual_decisions(pool, chapter_id, std::slice::from_ref(&decision)).await?;
    list_visual_decisions(pool, chapter_id).await
}

pub async fn load_story_material(
    pool: &SqlitePool,
    ws: &Workspace,
    chapter_id: &str,
) -> Result<StoryMaterial> {
    let all_pages = db::list_pages(pool, chapter_id, ws.root()).await?;
    let all_panels = db::list_chapter_panels(pool, chapter_id).await?;
    let decisions = list_visual_decisions(pool, chapter_id).await?;
    let excluded: HashSet<&str> = decisions
        .iter()
        .filter(|d| d.excluded)
        .map(|d| d.visual_id.as_str())
        .collect();
    let panels: Vec<PanelRecord> = all_panels
        .iter()
        .filter(|p| !excluded.contains(p.id.as_str()) && !excluded.contains(p.page_id.as_str()))
        .cloned()
        .collect();
    // A split page whose panels are all skipped MUST NOT fall back to its full source image.
    let pages: Vec<Page> = all_pages
        .into_iter()
        .filter(|p| {
            !excluded.contains(p.id.as_str())
                && (!all_panels.iter().any(|pa| pa.page_id == p.id)
                    || panels.iter().any(|pa| pa.page_id == p.id))
        })
        .collect();
    let active_pages: HashSet<&str> = pages.iter().map(|p| p.id.as_str()).collect();
    let regions = db::list_chapter_text_regions(pool, chapter_id)
        .await?
        .into_iter()
        .filter(|r| {
            if !active_pages.contains(r.page_id.as_str()) {
                return false;
            }
            if let Some(panel_id) = &r.panel_id {
                return !excluded.contains(panel_id.as_str());
            }
            let page_panels = all_panels
                .iter()
                .filter(|p| p.page_id == r.page_id)
                .cloned()
                .collect::<Vec<_>>();
            assign_region_panel(&r.polygon, &page_panels)
                .is_none_or(|id| !excluded.contains(id.as_str()))
        })
        .collect();
    Ok(StoryMaterial {
        pages,
        panels,
        regions,
        decisions,
    })
}

pub async fn mark_script_selection(
    pool: &SqlitePool,
    chapter_id: &str,
    audio_mode: &str,
    revision: i64,
) -> Result<()> {
    let result = sqlx::query("UPDATE chapters SET script_audio_mode = ?, script_story_revision = ? WHERE id = ? AND story_revision = ?")
        .bind(audio_mode).bind(revision).bind(chapter_id).bind(revision).execute(pool).await?;
    ensure!(
        result.rows_affected() == 1,
        "Nội dung giữ/bỏ đã thay đổi trong lúc tạo kịch bản. Hãy tạo lại kịch bản."
    );
    Ok(())
}
