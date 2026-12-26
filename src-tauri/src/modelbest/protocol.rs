use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
#[cfg(test)]
use std::collections::HashMap;

use super::audio::UNIT;

#[derive(Clone, Copy, serde::Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Audio,
    Omni,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Self::Audio => "audio",
            Self::Omni => "omni",
        }
    }

    pub fn validate(self, event: &Value) -> Result<(), String> {
        let config = &event["session_config"];
        if event["type"] != "session.created" || event["session_id"].as_str().unwrap_or_default().trim().is_empty() {
            return Err("面壁未返回有效的会话编号，请重新连接".into());
        }
        // Some servers only echo part of the requested settings.
        if !config.is_null() && !config.is_object() {
            return Err("面壁返回的会话配置格式无效".into());
        }
        if config.get("fc_duplex").is_some_and(|v| v != true) {
            return Err("面壁未开启 FC 双工，请检查所选模型是否支持工具调用".into());
        }
        if config.get("generate_audio").is_some_and(|v| v != true) {
            return Err("面壁未开启语音输出，请检查模型配置".into());
        }
        if config.get("mode").is_some_and(|v| v != self.name()) {
            return Err("面壁返回的输入模式与请求不一致，请检查模型是否支持共享画面".into());
        }
        Ok(())
    }
}

#[cfg(test)]
pub fn init() -> Value {
    json!({"type":"session.init","payload":{
        "fc_duplex":true,"generate_audio":true,
        "system":{
            "segments":[{"kind":"text","text":"你是 AIPP 的实时语音助手。请用简短自然的中文回答，用户插话时听取最新要求。仅能看到本次发送的测试图，不能操作电脑。用户问本机时间时调用工具。"}],
            "tools":[{"type":"function","function":{
                "name":"get_local_time","description":"读取本机当前时刻，不接受参数",
                "parameters":{"type":"object","properties":{},"required":[],"additionalProperties":false}
            }}]
        }
    }})
}

// A known, unchanging test source. Never sample the user's desktop or camera here.
#[cfg(test)]
pub fn test_frame() -> Result<String, String> {
    let image = image::RgbImage::from_fn(640, 360, |x, y| {
        let dx = x as i32 - 200;
        let dy = y as i32 - 180;
        if dx * dx + dy * dy <= 72 * 72 {
            image::Rgb([221, 64, 66])
        } else if (368..512).contains(&x) && (108..252).contains(&y) {
            image::Rgb([41, 107, 212])
        } else {
            image::Rgb([249, 250, 252])
        }
    });
    let mut bytes = vec![];
    image::codecs::jpeg::JpegEncoder::new(&mut bytes).encode_image(&image)
        .map_err(|_| "测试画面编码失败")?;
    Ok(STANDARD.encode(bytes))
}

pub fn append(index: u64, pcm: &[f32], frame: Option<&str>) -> Value {
    debug_assert_eq!(pcm.len(), UNIT);
    let mut bytes = Vec::with_capacity(UNIT * 4);
    for sample in pcm {
        let value = if sample.is_finite() { sample.clamp(-1., 1.) } else { 0. };
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    let mut input = json!({"input_id":format!("unit_{index:06}"),"audio_base64":STANDARD.encode(bytes)});
    if let Some(jpeg) = frame {
        input["video_frames"] = json!([jpeg]);
    }
    json!({"type":"input.append","input":input})
}

pub fn spoken(event: &Value) -> Result<(String, Vec<f32>), String> {
    let text = event["steps"].as_array().into_iter().flatten()
        .filter(|s| s["kind"] == "text").filter_map(|s| s["text"].as_str()).collect();
    let Some(audio) = event["audio"].as_str().filter(|s| !s.is_empty()) else {
        return Ok((text, vec![]));
    };
    if event["sample_rate"] != 24000 || audio.len() > 512000 {
        return Err("口播音频格式或长度异常".into());
    }
    let bytes = STANDARD.decode(audio).map_err(|_| "无法解码口播音频")?;
    if bytes.len() % 4 != 0 {
        return Err("口播音频不完整".into());
    }
    let samples = bytes.chunks_exact(4).map(|b| {
        let sample = f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        if sample.is_finite() { sample.clamp(-1., 1.) } else { 0. }
    }).collect();
    Ok((text, samples))
}

#[cfg(test)]
#[derive(Default)]
pub struct Tools(HashMap<String, String>);

#[cfg(test)]
impl Tools {
    pub fn result(&mut self, event: &Value) -> Result<Value, String> {
        let id = event["tool_call_id"].as_str().filter(|s| !s.trim().is_empty() && s.len() <= 128)
            .ok_or("面壁工具调用缺少有效编号")?;
        if !self.0.contains_key(id) && self.0.len() >= 256 {
            return Err("已达到本次试用的工具调用上限".into());
        }
        let content = self.0.entry(id.into()).or_insert_with(|| {
            let call = &event["call"];
            let args = &call["arguments"];
            let parsed = args.as_str().and_then(|s| serde_json::from_str::<Value>(s).ok());
            let empty = parsed.as_ref().unwrap_or(args).as_object().is_some_and(|a| a.is_empty());
            if event["type"] != "response.tool_call.done" || !event["error"].is_null()
                || call["name"] != "get_local_time" || !empty
                || !call.as_object().is_some_and(|fields| fields.len() == 2) {
                return "未执行，工具或参数无效".into();
            }
            chrono::Local::now().format("%H:%M:%S").to_string()
        });
        Ok(json!({"type":"input.tool_result","tool_call_id":id,"content":content}))
    }
}

pub const SESSION_TIMEOUT: &str = "已达到本次通话时长上限";

pub fn failure(event: &Value) -> Option<String> {
    let message = match event["type"].as_str()? {
        "session.closed" => match event["reason"].as_str() {
            Some("input_mode_error") => "面壁拒绝了音视频格式",
            Some("timeout") => SESSION_TIMEOUT,
            Some("model_protocol_error") => "面壁模型输出异常",
            _ => "面壁已关闭连接，请重新连接",
        },
        "error" => match event["code"].as_str().or_else(|| event["error"]["code"].as_str()) {
            Some("queue_full" | "worker_busy") => "面壁服务繁忙，请稍后重试",
            _ => "面壁会话启动或处理失败，请重新连接",
        },
        _ => return None,
    };
    Some(message.into())
}
