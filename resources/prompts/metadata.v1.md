# Prompt: metadata (v1)

Generate YouTube publishing metadata in Vietnamese from the series name and chapter summary.
Return strictly valid JSON:
- `title` (<= 100 characters, no `<` or `>`)
- `description`
- `tags` (array of strings)
