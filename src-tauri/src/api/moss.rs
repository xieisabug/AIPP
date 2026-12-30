//! MOSS lists account-specific IDs without endpoint or modality metadata.
//! Only chat and transcription have corresponding provider consumers in AIPP.
//! https://platform.moss.cn/docs/reference/models/
use crate::db::llm_db::DEFAULT_MODEL_REQUEST_MODE;

pub const ENDPOINT: &str = "https://api.moss.cn/v1/";
pub const TRANSCRIPTION: &str = "audio_transcriptions";

pub fn mode(code: &str) -> &'static str {
    match code {
        "nex-n2.6" | "nex-n2.6-2026-11-05" | "kimi-k3" | "kimi-k3.1-pro" => {
            DEFAULT_MODEL_REQUEST_MODE
        }
        "moss-transcribe-diarize-pro" | "moss-transcribe-diarize-pro-2026-07-03" => TRANSCRIPTION,
        _ => "unsupported",
    }
}

pub fn purpose(code: &str) -> &'static str {
    match mode(code) {
        DEFAULT_MODEL_REQUEST_MODE => "多模态对话",
        TRANSCRIPTION => "语音识别",
        _ if code.starts_with("moss-ttsd-") => "多人语音合成",
        _ if code.starts_with("moss-tts-") => "语音合成",
        _ if code.starts_with("moss-voice-") => "音色设计",
        _ if code.starts_with("moss-image-") => "图片生成",
        _ if code.starts_with("moss-mova-") => "视频生成",
        _ if code.starts_with("moss-vl-realtime-") => "实时视频理解",
        _ if code.starts_with("moss-vl-") => "图像与视频理解",
        _ if code.starts_with("moss-live-") => "实时音视频",
        _ => "暂未适配",
    }
}

pub fn validate_selection(code: &str) -> Result<(), String> {
    if mode(code) == "unsupported" {
        return Err(format!("MOSS 模型 {code}（{}）暂不能用于对话或语音识别", purpose(code)));
    }
    Ok(())
}

pub fn non_chat(api: &str, code: &str) -> bool {
    api.eq_ignore_ascii_case("moss") && mode(code) != DEFAULT_MODEL_REQUEST_MODE
}
