//! Google's native GenerateContent format. Native parts, including thought signatures, are kept verbatim for the next turn.
use super::{End, Extra, Manner, New, Part, alive, begun, done, number};
use base64::Engine;
use serde_json::{Value, json};

pub fn head(b: &Value, m: &Manner) -> Value {
    let mut out = json!({});
    if let Some(instructions) = b["instructions"].as_str().filter(|s| !s.is_empty()) {
        out["systemInstruction"] = json!({"parts": [{"text": instructions}]});
    }
    if let Some(tools) = b["tools"].as_array().filter(|a| !a.is_empty()) {
        out["tools"] = json!([{"functionDeclarations": tools.iter().map(|t| json!({"name":t["name"], "description":t["description"], "parametersJsonSchema":t["parameters"]})).collect::<Vec<_>>()}]);
        out["toolConfig"] = json!({"functionCallingConfig":{"mode": if b["tool_choice"] == "required" && m.with(Extra::Forced) { "ANY" } else { "AUTO" }}});
    }
    if m.depth != super::Depth::Silent {
        let effort = b["reasoning"]["effort"].as_str().unwrap_or("");
        if matches!(effort, "none" | "minimal") {
            out["generationConfig"]["thinkingConfig"] = json!({"thinkingBudget":0});
        } else if !effort.is_empty() {
            out["generationConfig"]["thinkingConfig"] = json!({"thinkingLevel":effort});
        }
    }
    out
}

/// The internal call ID carries the native name and optional ID, so results can be translated without rewriting cached native turns.
fn reference(id: Option<&str>, name: &str, unique: u64) -> String {
    let data = serde_json::to_vec(&(id, name, unique)).expect("strings");
    format!("gemini_{}", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(data))
}

fn native(call: &str) -> Option<(Option<String>, String)> {
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(call.strip_prefix("gemini_")?).ok()?;
    let (id, name, _): (Option<String>, String, u64) = serde_json::from_slice(&bytes).ok()?;
    Some((id, name))
}

pub fn said(input: &Value) -> Vec<Value> {
    let New { results, parts } = New::of(input);
    let mut all = vec![];
    for (call, result) in results {
        let Some((id, name)) = native(call) else { continue };
        let mut response = json!({"name":name,"response":{"result":result}});
        if let Some(id) = id {
            response["id"] = json!(id);
        }
        all.push(json!({"functionResponse":response}));
    }
    all.extend(parts.into_iter().filter_map(|part| match part {
        Part::Text(text) => Some(json!({"text":text})),
        Part::Picture(url) => {
            let (mime, data) = url.strip_prefix("data:")?.split_once(";base64,")?;
            Some(json!({"inlineData":{"mimeType":mime,"data":data}}))
        }
    }));
    if all.is_empty() { vec![] } else { vec![json!({"role":"user","parts":all})] }
}

pub struct Reading {
    id: String,
    parts: Vec<Value>,
    calls: Vec<(String, String, String)>,
    text: String,
    usage: Value,
    stop: Option<String>,
}

impl Default for Reading {
    fn default() -> Self {
        Self { id: format!("gemini_{}", number()), parts: vec![], calls: vec![], text: String::new(), usage: json!({}), stop: None }
    }
}

impl Reading {
    pub fn take(&mut self, value: &Value) -> Vec<Value> {
        let candidate = &value["candidates"][0];
        let mut out = vec![];
        for part in candidate["content"]["parts"].as_array().into_iter().flatten() {
            self.parts.push(part.clone());
            if let Some(call) = part.get("functionCall") {
                let name = call["name"].as_str().unwrap_or("");
                if name.is_empty() {
                    continue;
                }
                let native_id = call["id"].as_str();
                let id = reference(native_id, name, number());
                let args = call.get("args").cloned().unwrap_or(json!({})).to_string();
                out.extend([begun(&id, &id, name), done(&id, &args)]);
                self.calls.push((name.into(), id, args));
            } else if let Some(text) = part["text"].as_str() {
                if part["thought"] == true {
                    out.push(json!({"type":"response.reasoning_text.delta","delta":text}));
                } else {
                    self.text += text;
                }
            }
        }
        if let Some(stop) = candidate["finishReason"].as_str().or(value["promptFeedback"]["blockReason"].as_str()) {
            self.stop = Some(stop.into());
        }
        if let Some(usage) = value["usageMetadata"].as_object() {
            self.usage
                .as_object_mut()
                .expect("usage is an object")
                .extend(usage.iter().filter(|(_, value)| !value.is_null()).map(|(key, value)| (key.clone(), value.clone())));
        }
        if out.is_empty() { alive() } else { out }
    }

    pub fn at_once(&mut self, value: &Value) -> Vec<Value> {
        let mut out = vec![];
        if let Some(chunks) = value.as_array() {
            for chunk in chunks {
                out.extend(self.take(chunk));
            }
        } else if value["candidates"].is_array() || value["promptFeedback"].is_object() {
            out.extend(self.take(value));
        } else {
            return vec![json!({"type":"error","message":"回答的不是 GenerateContent API"})];
        }
        out.retain(|e| e["type"] != "alive");
        out.extend(self.end());
        out
    }

    pub fn end(&mut self) -> Vec<Value> {
        let bad = match self.stop.as_deref() {
            Some("STOP") => None,
            Some("MAX_TOKENS") => Some(("response.incomplete", "MAX_TOKENS".into())),
            Some(reason) => Some(("response.failed", reason.to_string())),
            None => Some(("response.failed", "连接提前结束：未返回 finishReason".into())),
        };
        let parts = std::mem::take(&mut self.parts);
        let kept = if parts.is_empty() { vec![] } else { vec![json!({"role":"model","parts":parts})] };
        let u = &self.usage;
        let n = |name: &str| u[name].as_u64().unwrap_or(0);
        let mut usage = json!({"input_tokens":u["promptTokenCount"].as_u64(),"output_tokens":u["candidatesTokenCount"].as_u64().map(|output|output + n("thoughtsTokenCount")),
            "input_tokens_details":{"cached_tokens":n("cachedContentTokenCount")},"output_tokens_details":{"reasoning_tokens":n("thoughtsTokenCount")}});
        if u["cost"].is_number() {
            usage["cost"] = u["cost"].clone();
        }
        End { id: self.id.clone(), calls: std::mem::take(&mut self.calls), text: std::mem::take(&mut self.text), kept, usage, bad }.told()
    }
}
