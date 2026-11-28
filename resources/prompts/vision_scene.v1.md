# Prompt: vision_scene (v1)

Analyze the provided comic panels in reading order together with the series character sheet.
Return strictly valid JSON matching the `vision_scene` schema:
- `panels`: array of `{ panel_id, scene_summary, characters, emotion, dialogues: [{ region_id, speaker, text_original, text_vi }] }`
- Keep character names consistent with the glossary and character sheet.
