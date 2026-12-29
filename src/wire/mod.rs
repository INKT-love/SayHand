//! Services the user brings along: an address, a key and the name of a model. The rest of the program speaks OpenAI's Responses API and
//! nothing else. What a service speaks is turned into that here, on its way out and on its way in.
//!
//! These services remember nothing: every question brings the whole conversation along, see `conversation.rs`. So what was said is turned
//! into the words of the service once and never again, and an answer goes back exactly as it came. Some services tie their thoughts to
//! that, and all of them only find in their cache what is the same letter by letter.
//!
//! What a service takes differs even among those that speak the same language. `Manner` says how it wants to be asked; `probe.rs` finds that
//! out before the service is used for the first time.
//!
//! The ways from one language into the other began as `endpoint.rs` by INKT-love (https://github.com/Lenfaa/SayHand/pull/7).
use anyhow::{Context, Result, bail};
use bytes::Bytes;
use futures_util::{Stream, StreamExt};
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderValue};
use reqwest::{RequestBuilder, Url};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeSet, VecDeque};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

mod chat;
mod messages;
mod responses;
mod gemini;
#[cfg(test)]
pub mod tests;

/// The beginning of the id of a call the model never made as one: it has written it down as text. What became of it is told as text, too.
pub const WRITTEN: &str = "written_";
/// The version of Anthropic's API that every service knows that is made after it. Nothing we use has changed since.
const VERSION: &str = "2023-06-01";
/// Claude has to be told how long an answer may get. The others know by themselves.
const LONGEST: u64 = 16_000;
/// More than this is no answer of a model.
const TOO_MUCH: usize = 16 << 20;

/// The language a service speaks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    /// OpenAI's newer one.
    #[default]
    Responses,
    /// OpenAI's older one, which nearly everybody offers.
    #[serde(alias = "chat_completions", alias = "chat/completions")]
    Chat,
    /// Anthropic's.
    Messages,
    #[serde(alias = "gemini", alias = "generateContent")]
    GenerateContent,
}

/// Explicit transport overrides. These contain no credential values and do not imply that a service was tested.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    pub format: Option<Format>,
    pub max_output_tokens: Option<u32>,
    pub key_header: Option<String>,
}

/// Local measurements only. No address, headers, model text, images, arguments or credential values belong here.
#[derive(Clone, Debug, Default)]
pub struct RequestInfo {
    pub id: u64,
    pub history_items: usize,
    pub history_bytes: usize,
    pub input_items: usize,
    pub input_bytes: usize,
    pub removed_images: usize,
    pub removed_image_bytes: usize,
}

type Report = Arc<dyn Fn(Value) + Send + Sync>;

/// Owned by one HTTP operation, including its stream. Dropping it records an uncertain cancellation.
pub struct Transfer {
    info: RequestInfo,
    began: Instant,
    sent: Option<Instant>,
    request_bytes: usize,
    submitted_bytes: usize,
    attempt: u32,
    headers_ms: Option<u64>,
    first_event_ms: Option<u64>,
    status: Option<u16>,
    finished: bool,
    report: Option<Report>,
}

impl Transfer {
    pub fn new(info: RequestInfo) -> Self {
        Self { info, began:Instant::now(), sent:None, request_bytes:0, submitted_bytes:0, attempt:0, headers_ms:None, first_event_ms:None, status:None, finished:false, report:None }
    }

    pub fn reporting(mut self, report: impl Fn(Value) + Send + Sync + 'static) -> Self { self.report=Some(Arc::new(report)); self }
    pub fn details(&mut self, info: RequestInfo) { self.info=info; }
    pub fn prepared(&mut self, bytes: usize) { self.request_bytes=bytes; }

    pub fn sending(&mut self, bytes: usize) {
        self.request_bytes=bytes;
        self.submitted_bytes=self.submitted_bytes.saturating_add(bytes);
        self.attempt+=1;
        self.sent.get_or_insert_with(Instant::now);
        self.headers_ms=None;
        self.first_event_ms=None;
        self.status=None;
    }

    pub fn headers(&mut self, response: &reqwest::Response) {
        self.headers_ms=Some(self.elapsed());
        self.status=Some(response.status().as_u16());
    }

    fn elapsed(&self) -> u64 { self.began.elapsed().as_millis() as u64 }

    pub fn snapshot(&self, outcome: &'static str, unknown: bool) -> Value {
        json!({"id":self.info.id,"transport":"http","byte_scope":"serialized_json_body","attempt":self.attempt,"request_bytes":self.request_bytes,"attempted_bytes":self.submitted_bytes,
            "history_items":self.info.history_items,"history_bytes":self.info.history_bytes,"input_items":self.info.input_items,"input_bytes":self.info.input_bytes,
            "removed_images":self.info.removed_images,"removed_image_bytes":self.info.removed_image_bytes,
            "prepare_ms":self.sent.map(|sent|sent.saturating_duration_since(self.began).as_millis() as u64),
            "headers_ms":self.headers_ms,"first_event_ms":self.first_event_ms,"total_ms":self.elapsed(),"http_status":self.status,
            "outcome":outcome,"server_outcome_unknown":unknown})
    }

    pub fn finish(&mut self, outcome: &'static str, unknown: bool) -> Value {
        let value=self.snapshot(outcome,unknown);
        if !self.finished {
            self.finished=true;
            if let Some(report)=&self.report { report(value.clone()); }
        }
        value
    }

    fn rejected_attempt(&self) {
        if let Some(report)=&self.report { report(self.snapshot("http_rejected",false)); }
    }

    fn event(&mut self, event: &mut Value) {
        let kind=event["type"].as_str().unwrap_or("").to_string();
        if kind != "alive" && !kind.is_empty() && self.first_event_ms.is_none() { self.first_event_ms=Some(self.elapsed()); }
        let outcome=match kind.as_str() {
            "response.completed"=>Some(("completed",false)),"response.incomplete"=>Some(("incomplete",false)),
            "response.failed"=>Some(("failed",false)),"error"=>Some(("stream_error",true)),_=>None,
        };
        if let Some((outcome,unknown))=outcome {
            let stats=self.finish(outcome,unknown);
            // Never put measurements into `kept`, native output, or a request sent back to the provider.
            if event["response"].is_object() { event["response"]["transport"]=stats; }
            else { event["transport"]=stats; }
        }
    }
}

impl Drop for Transfer {
    fn drop(&mut self) {
        if !self.finished {
            self.finish(if self.sent.is_some() { "cancelled" } else { "not_sent" },self.sent.is_some());
        }
    }
}

impl Options {
    pub fn validate(&self) -> Result<(), String> {
        if self.max_output_tokens == Some(0) { return Err("max_output_tokens 至少为 1".into()); }
        if let Some(header) = &self.key_header {
            let parsed = reqwest::header::HeaderName::from_bytes(header.as_bytes()).map_err(|_| "无效的 Key 请求头".to_string())?;
            if ["host", "content-type", "content-length", "transfer-encoding", "connection", "cookie", "set-cookie"].contains(&parsed.as_str()) {
                return Err("Key 请求头不能覆盖传输或 Cookie 请求头".into());
            }
        }
        Ok(())
    }

    pub(crate) fn apply(&self, mut m: Manner) -> Manner {
        if let Some(format) = self.format { m.format = format; }
        m.max_output_tokens = self.max_output_tokens;
        m.key_header = self.key_header.clone();
        m
    }
}

/// How a service is told how long to think. Nobody complains about the words of the others, and most don't listen to them either.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Depth {
    /// Nothing is said about it.
    #[default]
    Silent,
    /// By one word: OpenAI, Gemini, xAI, Claude.
    Effort,
    /// The same word in a field of its own: OpenRouter, and most who speak the Responses API.
    Reasoning,
    /// On or off: DeepSeek, Kimi, GLM, MiniMax, 豆包, some of Claude.
    Thinking,
    /// On or off as well: 阿里云百炼.
    Enable,
}

/// What goes along with a question if the service does not mind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Extra {
    /// What was said so far is to be kept in the cache.
    Cache,
    /// The arguments of a function are to arrive while they are being written.
    Eager,
    /// The thoughts are to come along, sealed.
    Sealed,
    /// The answer is not to be stored.
    Unstored,
    /// How many tokens it took is to be told at the end of a stream.
    Counts,
    /// Whether there may be several calls in an answer.
    Several,
    /// It has to call a function.
    Forced,
    /// It gets its own thoughts back.
    Thoughts,
    /// The key goes into the header that Anthropic has made up for it.
    OwnHeader,
}

/// How a service wants to be asked.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Manner {
    pub format: Format,
    pub depth: Depth,
    /// The word for thinking as little as possible, where there is one.
    pub least: String,
    /// What it does not take.
    pub without: BTreeSet<Extra>,
    pub max_output_tokens: Option<u32>,
    pub key_header: Option<String>,
}

impl Format {
    /// Formats whose endpoint does not embed a model name. Native Gemini is added by `addresses_for`.
    pub const ALL: [Self; 3] = [Self::Responses, Self::Chat, Self::Messages];

    fn path(self) -> &'static str {
        match self {
            Self::Responses => "responses",
            Self::Chat => "chat/completions",
            Self::Messages => "messages",
            Self::GenerateContent => "models",
        }
    }

    /// The field with everything that is said.
    pub fn field(self) -> &'static str {
        match self { Self::Responses => "input", Self::GenerateContent => "contents", _ => "messages" }
    }

    /// Everything that can go along with a question in this language, in the order in which it can be done without.
    fn extras(self) -> &'static [Extra] {
        match self {
            Self::Responses => &[Extra::Sealed, Extra::Unstored, Extra::Several, Extra::Forced, Extra::Thoughts],
            Self::Chat => &[Extra::Counts, Extra::Several, Extra::Forced, Extra::Thoughts],
            Self::Messages => &[Extra::Cache, Extra::Eager, Extra::Several, Extra::Forced, Extra::Thoughts],
            Self::GenerateContent => &[Extra::Forced, Extra::Thoughts],
        }
    }
}

// ---- addresses ----

/// What is wrong with an address before anybody was asked.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BadAddress {
    Unreadable,
    /// Without encryption everybody on the way could read the key and see the screen.
    Open,
    /// The key does not belong into it: addresses end up in logs.
    Secret,
}

/// The address the user has written, without the end that belongs to one kind of question, and the language that this end speaks of.
pub fn base(written: &str) -> Result<(Url, Option<Format>), BadAddress> {
    let written = written.trim();
    let full = if written.contains("://") { written.to_string() } else { format!("https://{written}") };
    let mut url = Url::parse(&full).map_err(|_| BadAddress::Unreadable)?;
    let host = url.host_str().ok_or(BadAddress::Unreadable)?.to_string();
    match url.scheme() {
        "https" => {}
        "http" if near(&host) => {}
        "http" => return Err(BadAddress::Open),
        _ => return Err(BadAddress::Unreadable),
    }
    let secret = |k: &str| ["key", "api_key", "api-key", "token", "access_token"].contains(&k.to_lowercase().as_str());
    if !url.username().is_empty() || url.password().is_some() || url.query_pairs().any(|(k, _)| secret(&k)) {
        return Err(BadAddress::Secret);
    }
    url.set_fragment(None);
    let path = url.path().trim_end_matches('/').to_string();
    let native = path.ends_with(":generateContent") || path.ends_with(":streamGenerateContent");
    let said = if native {
        path.rfind("/models/").map(|at| (&path[..at], Format::GenerateContent))
    } else { Format::ALL.into_iter().find_map(|f| Some((path.strip_suffix(f.path())?.strip_suffix('/')?, f))) };
    let (root, format) = match said {
        Some((root, f)) => (root, Some(f)),
        None => (path.strip_suffix("/models").unwrap_or(&path), None),
    };
    url.set_path(root);
    Ok((url, format))
}

/// This computer, or one in the same house.
fn near(host: &str) -> bool {
    let host = host.trim_matches(['[', ']']);
    host.eq_ignore_ascii_case("localhost")
        || host.parse::<std::net::IpAddr>().is_ok_and(|ip| match ip {
            std::net::IpAddr::V4(v4) => v4.is_loopback() || v4.is_private(),
            std::net::IpAddr::V6(v6) => v6.is_loopback() || v6.is_unique_local(),
        })
}

/// The address of a part of the service.
pub fn under(base: &Url, path: &str) -> String {
    let mut url = base.clone();
    url.set_path(&format!("{}/{path}", base.path().trim_end_matches('/')));
    url.to_string()
}

/// `/v1`, `/api/v3`, `/v1beta/openai`: nothing is missing here.
fn has_version(base: &Url) -> bool {
    base.path_segments().into_iter().flatten().any(|s| s.strip_prefix('v').is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit())))
}

/// The roots below which the parts of the service may be, the likeliest first. Whoever copies an address from somewhere often leaves the
/// version out.
pub fn roots(base: &Url) -> Vec<Url> {
    if has_version(base) {
        return vec![base.clone()];
    }
    let mut versioned = base.clone();
    versioned.set_path(&format!("{}/v1", base.path().trim_end_matches('/')));
    vec![versioned, base.clone()]
}

/// Where a question may have to go, and in which language, the likeliest first.
pub fn addresses(written: &str) -> Result<Vec<(Format, String)>, BadAddress> {
    let (base, said) = base(written)?;
    if said == Some(Format::GenerateContent) {
        let mut address = Url::parse(written.trim()).map_err(|_| BadAddress::Unreadable)?;
        address.set_fragment(None);
        return Ok(vec![(Format::GenerateContent, address.to_string())]);
    }
    if let Some(f) = said {
        return Ok(vec![(f, under(&base, f.path()))]);
    }
    let mut formats = Format::ALL.to_vec();
    if format!("{}{}", base.host_str().unwrap_or(""), base.path()).to_lowercase().contains("anthropic") {
        formats.rotate_right(1);
    }
    Ok(formats.into_iter().flat_map(|f| roots(&base).into_iter().map(move |r| (f, under(&r, f.path())))).collect())
}

/// Native Gemini embeds the selected model in the path. Other explicit formats keep normal root discovery.
pub fn addresses_for(written: &str, model: &str, format: Option<Format>) -> Result<Vec<(Format, String)>, BadAddress> {
    let (root, inferred) = base(written)?;
    let chosen = format.or(inferred);
    if chosen == Some(Format::GenerateContent) {
        let streaming = !written.trim().split('?').next().unwrap_or("").trim_end_matches('/').ends_with(":generateContent");
        let roots = if inferred.is_some() { vec![root] } else { roots(&root) };
        return Ok(roots.into_iter().map(|r| (Format::GenerateContent, gemini_address(&r, model, streaming))).collect());
    }
    if let Some(format) = chosen {
        let roots = if inferred.is_some() { vec![root] } else { roots(&root) };
        return Ok(roots.into_iter().map(|r| (format, under(&r, format.path()))).collect());
    }
    let mut all = addresses(written)?;
    all.extend(roots(&root).into_iter().map(|r| (Format::GenerateContent, gemini_address(&r, model, true))));
    Ok(all)
}

fn gemini_address(base: &Url, model: &str, stream: bool) -> String {
    let mut url = base.clone();
    let method = if stream { "streamGenerateContent" } else { "generateContent" };
    url.path_segments_mut().expect("HTTP URL").pop_if_empty().push("models").push(&format!("{}:{method}", model.trim_start_matches("models/")));
    let query: Vec<_> = url.query_pairs().filter(|(k, _)| k != "alt").map(|(k, v)| (k.into_owned(), v.into_owned())).collect();
    url.set_query(None);
    url.query_pairs_mut().extend_pairs(query);
    if stream { url.query_pairs_mut().append_pair("alt", "sse"); }
    url.to_string().trim_end_matches('?').into()
}

// ---- questions ----

impl Manner {
    pub fn new(format: Format) -> Self {
        Self { format, ..Self::default() }
    }

    fn with(&self, e: Extra) -> bool {
        !self.without.contains(&e)
    }

    /// What it can be made to do without, given what it said when it turned a question down. None: there is nothing left.
    pub fn yielding(&self, error: &str) -> Option<Self> {
        self.minding(error).or_else(|| {
            // it does not say what it minds
            let mut next = self.clone();
            match self.format.extras().iter().find(|e| self.with(**e)) {
                Some(e) => drop(next.without.insert(*e)),
                None if self.depth != Depth::Silent => next.depth = Depth::Silent,
                None => return None,
            }
            Some(next)
        })
    }

    /// The same, but only if it says what it minds.
    pub fn minding(&self, error: &str) -> Option<Self> {
        let low = error.to_lowercase();
        let has = |words: &[&str]| words.iter().any(|w| low.contains(w));
        let named = |e: Extra| match e {
            Extra::Cache => has(&["cache_control"]),
            Extra::Eager => has(&["eager_input_streaming"]),
            Extra::Sealed => has(&["encrypted_content", "'include'", "\"include\"", "`include`", "include["]),
            Extra::Unstored => has(&["'store'", "\"store\"", "`store`", "parameter: store"]),
            Extra::Counts => has(&["stream_options", "include_usage"]),
            Extra::Several => has(&["parallel_tool"]),
            Extra::Forced => has(&["tool_choice", "tool choice"]),
            Extra::Thoughts => has(&["reasoning_content", "reasoning_details"]),
            Extra::OwnHeader => false,
        };
        let mut next = self.clone();
        let about_depth = self.depth != Depth::Silent && has(&["thinking", "reasoning", "effort"]);
        match self.format.extras().iter().find(|e| self.with(**e) && named(**e)) {
            Some(e) => drop(next.without.insert(*e)),
            None if about_depth => next.depth = Depth::Silent,
            None => return None,
        }
        Some(next)
    }

    /// Say how long it is to think. `effort`: as the Responses API has it; empty: as long as it likes.
    fn deepen(&self, out: &mut Value, effort: &str) {
        let little = matches!(effort, "none" | "minimal");
        let word = if little { self.least.as_str() } else { effort };
        if effort.is_empty() {
            return;
        }
        match self.depth {
            Depth::Silent => {}
            Depth::Effort | Depth::Reasoning if word.is_empty() => {}
            Depth::Effort if self.format == Format::Messages => out["output_config"] = json!({"effort": word}),
            Depth::Effort => out["reasoning_effort"] = json!(word),
            Depth::Reasoning => out["reasoning"] = json!({"effort": word}),
            Depth::Thinking if little => out["thinking"] = json!({"type": "disabled"}),
            Depth::Thinking => out["thinking"] = json!({"type": if self.format == Format::Messages { "adaptive" } else { "enabled" }}),
            Depth::Enable => out["enable_thinking"] = json!(!little),
        }
    }

    /// Everything of a question except what is said.
    pub fn head(&self, body: &Value) -> Value {
        let mut out = match self.format {
            Format::Responses => responses::head(body, self),
            Format::Chat => chat::head(body, self),
            Format::Messages => messages::head(body, self),
            Format::GenerateContent => gemini::head(body, self),
        };
        if self.format != Format::GenerateContent { self.deepen(&mut out, body["reasoning"]["effort"].as_str().unwrap_or("")); }
        if let Some(limit) = body["max_output_tokens"].as_u64().or(self.max_output_tokens.map(u64::from)) {
            match self.format {
                Format::Responses => out["max_output_tokens"] = json!(limit),
                Format::Messages => out["max_tokens"] = json!(limit),
                Format::GenerateContent => out["generationConfig"]["maxOutputTokens"] = json!(limit),
                Format::Chat => {
                    let model = body["model"].as_str().unwrap_or("");
                    let reasoning = model.starts_with("gpt-6") || model.starts_with("gpt-5") || ["o1", "o3", "o4"].iter().any(|p| model.starts_with(p));
                    out[if reasoning { "max_completion_tokens" } else { "max_tokens" }] = json!(limit);
                }
            }
        }
        out
    }

    /// The rules, where they are the first thing that is said and not a field of their own.
    pub fn rules(&self, body: &Value) -> Option<Value> {
        let rules = body["instructions"].as_str().filter(|r| !r.is_empty() && self.format == Format::Chat)?;
        Some(json!({"role": "system", "content": rules}))
    }

    /// What is new, in the words of the service: the results of calls and what comes with them.
    pub fn said(&self, input: &Value) -> Vec<Value> {
        match self.format {
            Format::Responses => responses::said(input),
            Format::Chat => chat::said(input),
            Format::Messages => messages::said(input),
            Format::GenerateContent => gemini::said(input),
        }
    }

    /// An answer as it goes back with the next question: `kept` of the last event.
    pub fn kept(&self, kept: &Value) -> Vec<Value> {
        let mut all = kept.as_array().cloned().unwrap_or_default();
        if self.with(Extra::Thoughts) {
            return all;
        }
        all.retain(|i| i["type"] != "reasoning");
        for i in &mut all {
            if let Some(parts) = i.get_mut("parts").and_then(Value::as_array_mut) {
                parts.retain(|p| p["thought"] != true && (p["thoughtSignature"].is_null() || p["functionCall"].is_object()));
            }
            if let Some(blocks) = i.get_mut("content").and_then(Value::as_array_mut) {
                blocks.retain(|b| !matches!(b["type"].as_str(), Some("thinking" | "redacted_thinking")));
            }
            if let Some(i) = i.as_object_mut() {
                ["reasoning", "reasoning_content", "reasoning_details"].iter().for_each(|k| drop(i.remove(*k)));
            }
        }
        all
    }

    /// A question that stands for itself.
    pub fn whole(&self, body: &Value) -> Value {
        let mut out = self.head(body);
        out[self.format.field()] = self.rules(body).into_iter().chain(self.said(&body["input"])).collect();
        out
    }

    pub fn signed(&self, r: RequestBuilder, auth: Option<&HeaderValue>) -> RequestBuilder {
        let r = if self.format == Format::Messages { r.header("anthropic-version", VERSION) } else { r };
        let Some(auth) = auth else { return r };
        if self.key_header.is_none() && self.format != Format::GenerateContent && (self.format != Format::Messages || !self.with(Extra::OwnHeader)) {
            return r.header(AUTHORIZATION, auth.clone());
        }
        if self.key_header.as_ref().is_some_and(|name| name.eq_ignore_ascii_case("authorization")) { return r.header(AUTHORIZATION, auth.clone()); }
        let bare = auth.as_bytes().strip_prefix(b"Bearer ").unwrap_or(auth.as_bytes());
        let mut key = HeaderValue::from_bytes(bare).expect("a part of a valid header");
        key.set_sensitive(true);
        r.header(self.key_header.as_deref().unwrap_or(if self.format == Format::GenerateContent { "x-goog-api-key" } else { "x-api-key" }), key)
    }

    pub async fn post(&self, http: &reqwest::Client, address: &str, auth: Option<&HeaderValue>, body: Bytes) -> reqwest::Result<reqwest::Response> {
        self.signed(http.post(address), auth).header(CONTENT_TYPE, "application/json").body(body).send().await
    }
}

/// How a model says where something is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Places {
    /// In pixels of the picture.
    #[default]
    Pixels,
    /// From 0 to 1000 in both directions, whatever the size of the picture: 千问, Gemini.
    Thousandths,
}

/// To a model that counts in thousandths every picture is as large as this. Nothing else has to know that it counts in another way.
pub const GRID: (u32, u32) = (1000, 1000);

impl Places {
    /// The pixel of a picture of this size.
    pub fn pixel(self, (x, y): (f64, f64), size: (u32, u32)) -> (f64, f64) {
        match self {
            Self::Pixels => (x, y),
            Self::Thousandths => (x * size.0 as f64 / GRID.0 as f64, y * size.1 as f64 / GRID.1 as f64),
        }
    }
}

/// A service while it is being used.
#[derive(Debug)]
pub struct Service {
    pub address: String,
    pub places: Places,
    /// A picture of the size `crops::TRIED` arrives as it was sent.
    pub large: bool,
    /// It thinks before every answer, whatever it is told.
    pub thinks: bool,
    /// So many milliseconds an answer takes: at first as it was when it was tried, then as the quickest one since.
    ms: AtomicU64,
    manner: Mutex<Manner>,
}

impl Service {
    /// A manually selected format starts without a paid probe. Coordinates and timing are conservative assumptions, not measured capability.
    pub fn manual(written: &str, model: &str, options: &Options) -> Result<Self, String> {
        options.validate()?;
        let format = options.format.ok_or_else(|| "请先选择接口格式或显式检测服务能力".to_string())?;
        if model.trim().is_empty() { return Err("模型名称不能为空".into()); }
        let candidates = addresses_for(written, model, Some(format)).map_err(|_| "无效的服务地址".to_string())?;
        let address = candidates.first().ok_or_else(|| "无效的服务地址".to_string())?.1.clone();
        let mut manner = options.apply(Manner::new(format));
        manner.depth = match format { Format::Responses => Depth::Reasoning, Format::Chat | Format::GenerateContent => Depth::Effort, Format::Messages => Depth::Thinking };
        manner.least = "none".into();
        Ok(Self::new(&address, manner, (if format == Format::GenerateContent { Places::Thousandths } else { Places::Pixels }, false), false, 0))
    }
    pub fn new(address: &str, manner: Manner, (places, large): (Places, bool), thinks: bool, ms: u64) -> Self {
        Self { address: address.into(), places, large, thinks, ms: ms.into(), manner: Mutex::new(manner) }
    }

    pub fn pace(&self) -> Duration {
        Duration::from_millis(self.ms.load(Ordering::Relaxed))
    }

    /// An answer about a picture has come. It may have been tried in a bad moment, and nobody tries it again as long as it works.
    pub fn answered(&self, ms: u64) {
        if ms==0 { return; }
        let _=self.ms.fetch_update(Ordering::Relaxed,Ordering::Relaxed,|before|Some(if before==0 { ms } else { before.min(ms) }));
    }

    pub fn manner(&self) -> Manner {
        self.manner.lock().unwrap().clone()
    }

    /// Ask. `question`: as it is written in this manner. Services change: what one turns down by name today is left out from then on.
    pub async fn ask(&self, http: &reqwest::Client, auth: Option<&HeaderValue>, question: impl FnMut(&Manner) -> Bytes) -> Result<Answering> {
        self.ask_inner(http,auth,question,None).await
    }

    pub async fn ask_traced(&self, http: &reqwest::Client, auth: Option<&HeaderValue>, question: impl FnMut(&Manner) -> Bytes, transfer: Transfer) -> Result<Answering> {
        self.ask_inner(http,auth,question,Some(transfer)).await
    }

    async fn ask_inner(&self, http: &reqwest::Client, auth: Option<&HeaderValue>, mut question: impl FnMut(&Manner) -> Bytes, mut transfer: Option<Transfer>) -> Result<Answering> {
        let mut m = self.manner();
        loop {
            let body=question(&m);
            if let Some(trace)=transfer.as_mut() { trace.sending(body.len()); }
            let r = match m.post(http, &self.address, auth, body).await {
                Ok(response)=>response,
                Err(error)=>{ if let Some(trace)=transfer.as_mut() { trace.finish("transport_error",true); } return Err(error.into()); }
            };
            if let Some(trace)=transfer.as_mut() { trace.headers(&r); }
            let status = r.status();
            if status.is_success() {
                *self.manner.lock().unwrap() = m.clone();
                return Ok(Answering::new(r, m.format).with_transfer(transfer));
            }
            let text = r.text().await.unwrap_or_default();
            match m.minding(&text) {
                Some(next) if matches!(status.as_u16(), 400 | 422) => {
                    // A bad value does not imply the entire field is unknown.
                    // Dropping it here would silently cache the provider's default
                    // reasoning mode for every later request.
                    let low = text.to_lowercase();
                    if next.depth != m.depth && ![
                        "unknown_parameter", "unknown parameter", "unrecognized request argument", "unexpected keyword",
                        "unrecognized field", "unknown field", "unsupported_parameter", "extra_forbidden", "未知参数", "未知字段",
                    ].iter().any(|s| low.contains(s)) {
                        if let Some(trace) = transfer.as_mut() { trace.finish("reasoning_rejected", false); }
                        bail!("HTTP {status}: reasoning setting rejected; check the selected effort in settings");
                    }
                    if let Some(trace) = transfer.as_ref() { trace.rejected_attempt(); }
                    m = next;
                }
                _ => { if let Some(trace)=transfer.as_mut() { trace.finish("http_rejected",false); } bail!("HTTP {status}: {}", text.chars().take(300).collect::<String>()); }
            }
        }
    }

    /// Open the connection ahead of the first question.
    pub async fn warm(&self, http: &reqwest::Client) {
        if let Ok(mut url) = Url::parse(&self.address) {
            url.set_path("/");
            let _ = http.get(url).send().await;
        }
    }
}

/// What the model has written in its answer, if it has only written something. `r`: the response of the last event.
pub fn written(r: &Value) -> Option<&str> {
    r["said"].as_str()
}

/// The parts of something the user has said, results of calls that never were calls among them, and the results of the others.
struct New<'a> {
    results: Vec<(&'a str, &'a str)>,
    /// Texts, and pictures as data URLs.
    parts: Vec<Part<'a>>,
}

enum Part<'a> {
    Text(String),
    Picture(&'a str),
}

impl<'a> New<'a> {
    fn of(input: &'a Value) -> Self {
        let (mut results, mut parts) = (vec![], vec![]);
        if let Some(t) = input.as_str() {
            parts.push(Part::Text(t.into()));
        }
        for i in input.as_array().into_iter().flatten() {
            if i["type"] == "function_call_output" {
                let (id, what) = (i["call_id"].as_str().unwrap_or(""), i["output"].as_str().unwrap_or(""));
                if id.starts_with(WRITTEN) { parts.push(Part::Text(format!("Result of the call you wrote down as text: {what}"))) } else { results.push((id, what)) }
            }
            if let Some(t) = i["content"].as_str() {
                parts.push(Part::Text(t.into()));
            }
            for p in i["content"].as_array().into_iter().flatten() {
                match (p["text"].as_str(), p["image_url"].as_str()) {
                    (_, Some(url)) => parts.push(Part::Picture(url)),
                    (Some(t), _) if !t.is_empty() => parts.push(Part::Text(t.into())),
                    _ => {}
                }
            }
        }
        Self { results, parts }
    }
}

// ---- answers ----

/// Reads an answer that comes piece by piece, and tells it as the Responses API would.
///
/// The last event is `response.completed`, `response.incomplete`, `response.failed` or `error`. The response in it has two fields of ours:
/// `kept` is the answer as the service has to get it back with the next question, and `said` is what the model has written if it has called
/// no function at all.
pub struct Reading {
    kind: Kind,
    over: bool,
}

enum Kind {
    Responses(responses::Reading),
    Chat(chat::Reading),
    Messages(messages::Reading),
    GenerateContent(gemini::Reading),
}

/// An id that no other answer has. Those of the services are not always different from each other.
fn number() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// It is at work.
fn alive() -> Vec<Value> {
    vec![json!({"type": "alive"})]
}

fn begun(item: &str, call: &str, name: &str) -> Value {
    json!({"type": "response.output_item.added", "item": {"type": "function_call", "id": item, "call_id": call, "name": name}})
}

fn more(item: &str, args: &str) -> Value {
    json!({"type": "response.function_call_arguments.delta", "item_id": item, "delta": args})
}

fn done(item: &str, args: &str) -> Value {
    json!({"type": "response.function_call_arguments.done", "item_id": item, "arguments": args})
}

/// Arguments are written as they come to the model's mind, so they may be broken. It has to get back an object in any case.
fn object(args: &str) -> Value {
    serde_json::from_str(args).ok().filter(Value::is_object).unwrap_or_else(|| json!({"INVALID_JSON": args}))
}

/// The end of an answer, whatever the language.
struct End {
    id: String,
    /// Name, id and arguments of every call.
    calls: Vec<(String, String, String)>,
    text: String,
    kept: Vec<Value>,
    usage: Value,
    /// Why it ended, if that was no good reason: the kind of event and what the service says.
    bad: Option<(&'static str, String)>,
}

impl End {
    fn told(mut self) -> Vec<Value> {
        let mut out = vec![];
        let text = without_thoughts(&self.text);
        if self.calls.is_empty() && self.bad.is_none() && let Some((name, args)) = written_call(&text) {
            let (item, call) = ("written", format!("{WRITTEN}{}", self.id));
            out.extend([begun(item, &call, &name), done(item, &args)]);
            self.calls.push((name, call, args));
        }
        let mut output: Vec<Value> = if text.is_empty() { vec![] } else { vec![json!({"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": text}]})] };
        output.extend(self.calls.iter().map(|(name, id, args)| json!({"type": "function_call", "call_id": id, "name": name, "arguments": args})));
        let mut r = json!({"id": self.id, "output": output, "usage": self.usage, "kept": self.kept});
        let kind = match self.bad {
            Some((kind, why)) => {
                r["error"] = json!({"message": why});
                kind
            }
            None => "response.completed",
        };
        if self.calls.is_empty() && !text.is_empty() {
            r["said"] = json!(text);
        }
        out.push(json!({"type": kind, "response": r}));
        out
    }
}

/// Some services leave the thoughts in the text.
pub fn without_thoughts(text: &str) -> String {
    let t = text.trim_start();
    match t.strip_prefix("<think>").and_then(|t| t.split_once("</think>")) {
        Some((_, rest)) => rest.trim().into(),
        None => t.trim_end().into(),
    }
}

/// A call that was written into the text instead of being made: smaller models do that, and so do services that do not recognise the calls of
/// their models. The name of the function and its arguments.
fn written_call(text: &str) -> Option<(String, String)> {
    // nothing but the call, with whatever is put around it
    let t = text.trim();
    let from = t.find(['{', '['])?;
    let mut all = serde_json::Deserializer::from_str(&t[from..]).into_iter::<Value>();
    let v = all.next()?.ok()?;
    let around = |s: &str| {
        let bare: String = ["<tool_call>", "</tool_call>", "```json", "```"].iter().fold(s.to_string(), |s, w| s.replace(w, ""));
        bare.chars().all(char::is_whitespace)
    };
    if !around(&t[..from]) || !around(&t[from + all.byte_offset()..]) {
        return None;
    }
    let act = |steps: Value| Some((crate::action::ACT.to_string(), json!({"steps": steps}).to_string()));
    let steps = |v: &Value| v.as_array().is_some_and(|a| !a.is_empty() && a.iter().all(|s| s["do"].is_string()));
    if steps(&v) {
        return act(v);
    }
    if steps(&v["steps"]) {
        return act(v["steps"].clone());
    }
    if v["do"].is_string() {
        return act(json!([v]));
    }
    let name = v["name"].as_str().filter(|n| !n.is_empty())?.to_string();
    let args = ["arguments", "parameters", "input"].iter().find_map(|k| v.get(*k))?;
    let args = args.as_str().map_or_else(|| args.to_string(), String::from);
    serde_json::from_str::<Value>(&args).ok().filter(Value::is_object)?;
    Some((name, args))
}

impl Reading {
    pub fn new(format: Format) -> Self {
        let kind = match format {
            Format::Responses => Kind::Responses(responses::Reading::default()),
            Format::Chat => Kind::Chat(chat::Reading::default()),
            Format::Messages => Kind::Messages(messages::Reading::default()),
            Format::GenerateContent => Kind::GenerateContent(gemini::Reading::default()),
        };
        Self { kind, over: false }
    }

    /// One line of the stream, as the events it stands for.
    pub fn line(&mut self, line: &[u8]) -> Vec<Value> {
        let line = line.trim_ascii();
        match line.strip_prefix(b"data:").map(<[u8]>::trim_ascii) {
            _ if self.over => vec![],
            Some(b"[DONE]") => self.end(),
            Some(data) => serde_json::from_slice(data).map_or_else(|_| alive(), |v| self.take(&v)),
            // a comment keeps the connection alive
            None if line.starts_with(b":") => alive(),
            None => vec![],
        }
    }

    /// One event.
    pub fn take(&mut self, v: &Value) -> Vec<Value> {
        if self.over {
            return vec![];
        }
        // Responses has events of its own for that
        let error = v.get("error").filter(|e| !e.is_null() && !v["type"].as_str().is_some_and(|t| t.starts_with("response.")));
        let out = match (&mut self.kind, error) {
            (_, Some(e)) => {
                let what = e["message"].as_str().or(e.as_str()).map_or_else(|| e.to_string(), String::from);
                vec![json!({"type": "error", "message": what, "code": if e["code"].is_null() { &e["type"] } else { &e["code"] }})]
            }
            (Kind::Responses(r), _) => r.take(v),
            (Kind::Chat(r), _) => r.take(v),
            (Kind::Messages(r), _) => r.take(v),
            (Kind::GenerateContent(r), _) => r.take(v),
        };
        self.over |= out.last().is_some_and(last);
        out
    }

    /// Nothing more will come.
    pub fn end(&mut self) -> Vec<Value> {
        if std::mem::replace(&mut self.over, true) {
            return vec![];
        }
        match &mut self.kind {
            // these say so themselves, and have not
            Kind::Responses(_) | Kind::Messages(_) => vec![cut_off()],
            Kind::Chat(r) => r.end(),
            Kind::GenerateContent(r) => r.end(),
        }
    }

    /// An answer that has come in one piece, although a stream was asked for or because none was.
    pub fn at_once(&mut self, v: &Value) -> Vec<Value> {
        if v["error"].is_object() || v["error"].is_string() {
            return self.take(&json!({"error": v["error"]}));
        }
        self.over = true;
        match &mut self.kind {
            Kind::Responses(r) => r.at_once(v),
            Kind::Chat(r) => r.at_once(v),
            Kind::Messages(r) => r.at_once(v),
            Kind::GenerateContent(r) => r.at_once(v),
        }
    }
}

fn cut_off() -> Value {
    json!({"type": "error", "message": "连接提前结束"})
}

/// Nothing more comes after that.
fn last(e: &Value) -> bool {
    matches!(e["type"].as_str(), Some("response.completed" | "response.incomplete" | "response.failed" | "error"))
}

/// An answer on its way.
pub struct Answering {
    reading: Reading,
    stream: Pin<Box<dyn Stream<Item = reqwest::Result<Bytes>> + Send>>,
    buf: Vec<u8>,
    ready: VecDeque<Value>,
    /// Something of a stream has come, so it is not an answer in one piece.
    streams: bool,
    over: bool,
    data: Vec<String>,
    data_bytes: usize,
    transfer: Option<Transfer>,
}

impl Answering {
    pub fn new(r: reqwest::Response, format: Format) -> Self {
        let streams = r.headers().get(CONTENT_TYPE).and_then(|h| h.to_str().ok()).is_some_and(|h| h.to_ascii_lowercase().contains("text/event-stream"));
        Self { reading: Reading::new(format), stream: Box::pin(r.bytes_stream()), buf: vec![], ready: VecDeque::new(), streams, over: false, data: vec![], data_bytes: 0, transfer:None }
    }

    pub fn with_transfer(mut self, transfer: Option<Transfer>) -> Self { self.transfer=transfer; self }

    fn event(&mut self) {
        if self.data.is_empty() { return; }
        let data = std::mem::take(&mut self.data).join("\n");
        self.data_bytes = 0;
        self.ready.extend(self.reading.line(format!("data:{data}").as_bytes()));
    }

    fn line(&mut self, line: &[u8]) -> Result<()> {
        let line = std::str::from_utf8(line).context("流式回答不是 UTF-8")?.trim_end_matches(['\r', '\n']).trim_start_matches('\u{feff}');
        if line.is_empty() {
            self.event();
        } else if let Some(data) = line.strip_prefix("data:") {
            let data = data.strip_prefix(' ').unwrap_or(data);
            self.data_bytes = self.data_bytes.saturating_add(data.len() + 1);
            if self.data_bytes > TOO_MUCH { bail!("回答事件过长"); }
            self.data.push(data.into());
        } else if line.starts_with(':') {
            self.ready.extend(alive());
        }
        Ok(())
    }

    /// None: that was all.
    pub async fn next(&mut self) -> Result<Option<Value>> {
        let result=self.next_inner().await;
        if let Some(trace)=self.transfer.as_mut() {
            match &result {
                Ok(None)=>{ if !trace.finished { trace.finish("closed_early",true); } }
                Err(_)=>{ trace.finish("transport_error",true); }
                _=>{}
            }
        }
        result
    }

    async fn next_inner(&mut self) -> Result<Option<Value>> {
        loop {
            if let Some(mut v) = self.ready.pop_front() {
                self.over |= last(&v);
                if let Some(trace)=self.transfer.as_mut() { trace.event(&mut v); }
                return Ok(Some(v));
            }
            if self.over {
                return Ok(None);
            }
            match self.stream.next().await {
                Some(chunk) => {
                    self.buf.extend_from_slice(&chunk?);
                    if self.buf.len() > TOO_MUCH {
                        bail!("回答过长");
                    }
                    let start = self.buf.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&self.buf).trim_ascii_start();
                    self.streams = self.streams || [&b"data:"[..], b"event:", b":", b"id:", b"retry:"].iter().any(|p| start.starts_with(p));
                    while self.streams && let Some(p) = self.buf.iter().position(|&b| b == b'\n') {
                        let line: Vec<u8> = self.buf.drain(..=p).collect();
                        self.line(&line)?;
                    }
                }
                None => {
                    self.over = true;
                    let rest = std::mem::take(&mut self.buf);
                    if self.streams {
                        self.line(&rest)?;
                        self.event();
                        self.ready.extend(self.reading.end());
                    } else {
                        let v = serde_json::from_slice(&rest).ok().context("回答的不是 API")?;
                        self.ready.extend(self.reading.at_once(&v));
                    }
                }
            }
        }
    }
}
