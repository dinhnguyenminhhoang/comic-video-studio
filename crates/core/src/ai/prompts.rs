#[derive(Debug, Clone)]
pub struct LoadedPrompt {
    pub version: String,
    pub text: String,
}

/// Embedded prompts make packaged apps independent of the current working directory.
pub fn load_prompt(task: &str) -> LoadedPrompt {
    let (version, text) = match task {
        "vision_scene" => (
            "vision_scene.v1",
            include_str!("../../../../resources/prompts/vision_scene.v1.md"),
        ),
        "translate" => (
            "translate.v2",
            include_str!("../../../../resources/prompts/translate.v2.md"),
        ),
        "script" => (
            "script.v1",
            include_str!("../../../../resources/prompts/script.v1.md"),
        ),
        "metadata" => (
            "metadata.v1",
            include_str!("../../../../resources/prompts/metadata.v1.md"),
        ),
        "story_memory" => (
            "story_memory.v1",
            include_str!("../../../../resources/prompts/story_memory.v1.md"),
        ),
        "shorts_plan" => (
            "shorts_plan.v1",
            include_str!("../../../../resources/prompts/shorts_plan.v1.md"),
        ),
        _ => (
            "unknown",
            "Return strictly valid JSON matching the requested schema.",
        ),
    };
    LoadedPrompt {
        version: version.into(),
        text: text.into(),
    }
}
