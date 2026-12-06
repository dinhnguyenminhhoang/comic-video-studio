import { defaultAutomationSettings } from "./automation";
import type { CharacterProfile, LanguageStyle, ProjectSettings, ShortsSettings, TtsBackend, TtsConfig, VideoCard } from "./tauriApi";

export function defaultVideoCard(): VideoCard {
  return { enabled: false, text: "", image_path: null, pause_ms: 500 };
}

export function defaultShortsSettings(): ShortsSettings {
  return {
    auto_generate: false,
    aspect: "vertical9x16",
    mode: "sequential",
    target_duration_sec: 55,
    min_duration_sec: 30,
    max_duration_sec: 60,
    max_highlights: 3,
    use_ai_cuts: true,
    show_hook_banner: true,
    show_part_badge: true,
    burn_subtitles: true,
    use_main_bgm: true,
    use_main_logo: true,
    intro: defaultVideoCard(),
    outro: defaultVideoCard(),
  };
}

export const inputClass = "w-full rounded-md border border-zinc-700 bg-zinc-950 px-3 py-2 text-sm text-zinc-100 focus:border-indigo-500 focus:outline-none";
export const buttonClass = "rounded-md bg-indigo-600 px-3 py-2 text-sm text-white hover:bg-indigo-500 disabled:opacity-40";
export const secondaryButtonClass = "rounded-md border border-zinc-700 px-3 py-2 text-sm text-zinc-200 hover:bg-zinc-800 disabled:opacity-40";
export const DEFAULT_VOICE_PREVIEW_SAMPLE =
  "Everyone laughed and called him trash — until he drew his blade and shattered the entire arena in a single strike!";

export const defaultTtsConfig: TtsConfig = {
  backend: "local", model: "", voice: "en-US-AndrewMultilingualNeural", speed: 1.15,
  pitch: 0, volume: 1, instructions: "",
};
export function backendDefaults(backend: TtsBackend): Pick<TtsConfig, "backend" | "model" | "voice"> {
  return { backend, model: backend === "local" ? "" : backend === "gemini" ? "gemini-2.5-flash-preview-tts" : "gpt-4o-mini-tts",
    voice: backend === "local" ? "en-US-AndrewMultilingualNeural" : backend === "gemini" ? "Charon" : "onyx" };
}
export function defaultProjectSettings(): ProjectSettings {
  return { english_title: "", genre: "", setting: "", plot_summary: "", style_preset: "dramatic", emotion_level: 3,
    word_choice: "balanced", allow_slang: false, sample_lines: "", tts: { ...defaultTtsConfig }, pronunciations: [],
    automation: defaultAutomationSettings(), language: defaultLanguageStyle(),
    intro: defaultVideoCard(), outro: defaultVideoCard(), shorts: defaultShortsSettings() };
}
export function defaultLanguageStyle(): LanguageStyle {
  return { region: "standard", trend_slang: false, teencode: false, cheeky: false, profanity: 0, phrases: [], avoid: "" };
}
export function defaultCharacterProfile(): CharacterProfile {
  return { vietnamese_name: "", pronunciation: "", gender: "", age: "", personality: "", speech_style: "", pronouns: [], voice: null };
}
export const emotions = ["trung tính", "hồi hộp", "giận", "buồn", "vui", "dịu dàng", "kinh ngạc"];

export function sameTtsConfig(left: TtsConfig | null | undefined, right: TtsConfig): boolean {
  return !!left && left.backend === right.backend && left.model === right.model && left.voice === right.voice
    && left.speed === right.speed && left.pitch === right.pitch && left.volume === right.volume && left.instructions === right.instructions;
}

const EN_EDGE_VOICE_NAMES: Record<string, string> = {
  "en-US-AndrewMultilingualNeural": "Andrew Multilingual (US)",
  "en-US-ChristopherNeural": "Christopher (US)",
  "en-US-GuyNeural": "Guy (US)",
  "en-US-BrianMultilingualNeural": "Brian Multilingual (US)",
  "en-US-EricNeural": "Eric (US)",
  "en-US-SteffanNeural": "Steffan (US)",
  "en-US-JennyNeural": "Jenny (US)",
  "en-US-AriaNeural": "Aria (US)",
  "en-US-EmmaMultilingualNeural": "Emma Multilingual (US)",
  "en-US-AvaMultilingualNeural": "Ava Multilingual (US)",
  "en-GB-RyanNeural": "Ryan (UK)",
  "en-GB-SoniaNeural": "Sonia (UK)",
  "en-AU-WilliamNeural": "William (AU)",
};

export function voiceLabel(voice: string | null | undefined): string {
  if (voice && voice in EN_EDGE_VOICE_NAMES) return EN_EDGE_VOICE_NAMES[voice];
  if (voice?.startsWith("vieneu:")) return `VieNeu · ${voice.slice(7)}`;
  if (voice === "vi-VN-NamMinhNeural") return "Nam Minh (legacy)";
  if (voice === "vi-VN-HoaiMyNeural") return "Hoài My (legacy)";
  if (voice === "vieneu") return "VieNeu-TTS";
  return voice || "Chưa ghi nhận giọng";
}

export function isVieNeuVoice(voice: string): boolean {
  return voice === "vieneu" || voice.startsWith("vieneu:");
}
