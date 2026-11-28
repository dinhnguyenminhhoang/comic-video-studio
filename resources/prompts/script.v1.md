# Prompt: script (v1)

Write an engaging Vietnamese narration script for a YouTube comic recap video based on:
- `scenes` & translated dialogues
- Previous chapter summaries (up to 3 chapters)
- Target duration & series style prompt

Return strictly valid JSON:
- `segments`: array of `{ text, panel_ids }`
- `chapter_summary`: concise summary for continuity into the next chapter
