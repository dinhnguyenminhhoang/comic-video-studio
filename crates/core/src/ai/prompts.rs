use std::path::PathBuf;

pub struct LoadedPrompt {
    pub version: String,
    pub text: String,
}

/// Loads versioned prompt templates from `resources/prompts/<task>.v1.md`,
/// falling back to built-in defaults if running outside the repo root.
pub fn load_prompt(task: &str) -> LoadedPrompt {
    let version = format!("{task}.v1");
    let candidates = [
        PathBuf::from(format!("resources/prompts/{version}.md")),
        PathBuf::from(format!("../resources/prompts/{version}.md")),
    ];
    for p in candidates {
        if let Ok(content) = std::fs::read_to_string(&p) {
            if !content.trim().is_empty() {
                return LoadedPrompt {
                    version,
                    text: content,
                };
            }
        }
    }

    let fallback = match task {
        "vision_scene" => {
            "Analyze the provided comic panels in reading order with the character sheet and glossary. Return strictly valid JSON with `panels` array containing `panel_id`, `scene_summary`, `characters`, `emotion`, and `dialogues` (each with `region_id`, `speaker`, `text_original`, `text_vi`)."
        }
        "translate" => {
            "Translate comic dialogue items into natural Vietnamese following the provided glossary and character pronouns. Return strictly valid JSON `{ \"translations\": [{ \"region_id\": \"...\", \"translation\": \"...\" }] }`."
        }
        "script" => {
            "Write an engaging Vietnamese YouTube comic narration script based on the chapter scenes, translated dialogues, previous chapter summaries, style prompt, and target length. Return strictly valid JSON `{ \"chapter_summary\": \"...\", \"segments\": [{ \"text\": \"...\", \"panel_ids\": [\"...\"] }] }`."
        }
        "metadata" => {
            "Generate Vietnamese YouTube metadata from the series name and chapter summary. Return strictly valid JSON `{ \"title\": \"...\", \"description\": \"...\", \"tags\": [\"...\"] }`. Title must be <= 100 chars and contain no `<` or `>`."
        }
        _ => "Return strictly valid JSON matching the requested schema.",
    };

    LoadedPrompt {
        version,
        text: fallback.to_string(),
    }
}
