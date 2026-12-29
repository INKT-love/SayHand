const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { test } = require("node:test");
const { JSDOM, VirtualConsole } = require("jsdom");

const html = fs.readFileSync(path.join(__dirname, "../../assets/settings.html"), "utf8");

function fixture() {
  return {
    lang: "zh", first: false, page: "", use: "custom", gpt: "api", voice: "",
    acc: { deepseek: false, api: false, plan: false, custom: true },
    custom_profiles: ["codex"],
    custom: { name: "codex", endpoint: "responses", url: "https://example.test/v1", model: "vision-test", key_present: true, key_header: "", max_output_tokens: 8192, effort: "low", speech_mode: "key", speech_model: "sensevoice", speech_url: "http://127.0.0.1:18000/v1", speech_key_present: true },
    talk: { mode: "key", needs: "", key: "f8", name: "F8", mic: "", mics: ["Test microphone"], typing_only: false, transcription: false, cloud_live: false, speech_configured: true, local_speech: true },
    rows: [
      { id: "use", name: "model", value: "custom", options: [["gpt", "GPT"], ["deepseek", "DeepSeek"], ["custom", "thirdParty"]] },
      { id: "pointer", name: "pointer", value: "fast", options: [["slow", "slow"], ["fast", "fast"]] },
    ],
    prefs: { lines: [], most: 3000, log: false },
    status: { running: true, paused: false, hidden: false },
  };
}

function mount(initial = fixture()) {
  const messages = [], errors = [];
  let bridge;
  const console = new VirtualConsole();
  console.on("jsdomError", (error) => errors.push(error));
  const dom = new JSDOM(html, {
    url: "http://localhost/",
    runScripts: "dangerously",
    pretendToBeVisual: true,
    virtualConsole: console,
    beforeParse(window) {
      bridge = new window.EventTarget();
      bridge.postMessage = (message) => messages.push(JSON.parse(JSON.stringify(message)));
      window.chrome = { webview: bridge };
    },
  });
  const send = (say, data = {}) => bridge.dispatchEvent(new dom.window.MessageEvent("message", { data: { say, ...data } }));
  send("state", { state: structuredClone(initial) });
  const document = dom.window.document;
  const find = (id) => { const value = document.getElementById(id); assert.ok(value, id + " must be visible"); return value; };
  const click = (id) => find(id).click();
  const input = (id, value, event = "input") => {
    const field = find(id);
    field.value = value;
    field.dispatchEvent(new dom.window.Event(event, { bubbles: true }));
  };
  return { dom, document, messages, errors, send, find, click, input, close() { assert.deepEqual(errors, []); dom.window.close(); } };
}

test("independent Live settings are available with both DeepSeek and a custom executor", () => {
  for (const use of ["deepseek", "custom"]) {
    const state = fixture(); state.use = use; state.acc.deepseek = true;
    if (use === "custom") state.lang = "en";
    const ui = mount(state);
    ui.click("live-settings");
    assert.equal(ui.find("live-model").value, "gpt-live-1.2");
    assert.equal(ui.find("live-key").type, "password");
    assert.equal(ui.find("live-watch").checked, false);
    assert.match(ui.document.body.textContent, /Live.*\/v1\/live\/sessions/);
    ui.click("live-enabled");
    ui.input("live-url", "https://voice.example/v1");
    ui.input("live-key", "unit-test-live");
    ui.click("live-save");
    const save = ui.messages.findLast((m) => m.do === "save-live");
    assert.deepEqual(save.form, { enabled: true, url: "https://voice.example/v1", model: "gpt-live-1.2", key: "unit-test-live", watch: false });
    assert.equal(ui.messages.filter((m) => m.do === "save-custom").length, 0);
    state.live = { enabled: true, url: save.form.url, model: save.form.model, key_present: true, watch: false };
    ui.send("live-saved", { state });
    ui.click("live-settings");
    assert.equal(ui.find("live-key").value, "");
    ui.close();
  }
});

test("Live checks are explicit and never save or start a microphone session", () => {
  const ui = mount(); ui.click("live-settings");
  ui.input("live-key", "unit-test-live");
  ui.click("live-test");
  assert.equal(ui.messages.filter((m) => m.do === "test-live").length, 1);
  assert.equal(ui.messages.filter((m) => m.do === "save-live" || (m.do === "hear" && m.on)).length, 0);
  ui.send("live-tested", { result: { ok: true, model_listed: true } });
  assert.match(ui.find("live-feedback").textContent, /尚未验证/);
  ui.close();
});

test("changing the independent voice URL requires re-entering its key", () => {
  const state = fixture();
  state.live = { enabled: true, url: "https://voice.example/v1", model: "voice-test", key_present: true, watch: false };
  const ui = mount(state); ui.click("live-settings");
  assert.equal(ui.find("live-save").disabled, false);
  ui.input("live-url", "https://other.example/v1");
  assert.equal(ui.find("live-save").disabled, true);
  ui.input("live-key", "unit-test-new");
  assert.equal(ui.find("live-save").disabled, false);
  ui.send("failed", { why: "test validation error" });
  assert.match(ui.document.body.textContent, /test validation error/);
  assert.equal(ui.find("live-key").value, "unit-test-new");
  ui.close();
});

test("editing an executor preserves the independent Live choice", () => {
  const state = fixture(); state.custom.speech_mode = "live";
  const ui = mount(state); ui.click("account");
  assert.equal(ui.find("api-speech_mode").value, "live");
  assert.equal(ui.document.getElementById("api-speech_key"), null);
  ui.click("api-save");
  assert.equal(ui.messages.findLast((m) => m.do === "save-custom").form.speech_mode, "live");
  ui.close();
});

test("first-run connection page includes a working custom API entry", () => {
  const state = fixture();
  state.acc.custom = false;
  state.custom_profiles = [];
  const ui = mount(state);
  ui.click("f-custom");
  for (const id of ["api-url", "api-model", "api-key", "api-endpoint", "api-save"]) ui.find(id);
  assert.equal(ui.find("api-endpoint").options.length, 5);
  assert.equal(ui.find("api-key").type, "password");
  ui.close();
});

test("an existing custom account opens settings rather than first-run onboarding", () => {
  const ui = mount();
  ui.find("use-custom");
  ui.find("show-status");
  assert.equal(ui.document.getElementById("f-deepseek"), null);
  ui.click("account");
  assert.equal(ui.find("api-name").value, "codex");
  assert.equal(ui.find("api-effort").value, "low");
  assert.equal(ui.find("api-key").value, "");
  ui.close();
});

test("saving sends only supported fields, keeps speech separate, and clears keys after saving", () => {
  const ui = mount();
  ui.click("account");
  ui.input("api-key", "unit-test-secret");
  ui.input("api-speech_mode", "open", "change");
  ui.find("handsfree-info");
  ui.click("api-save");
  const save = ui.messages.findLast((m) => m.do === "save-custom");
  assert.equal(save.form.key, "unit-test-secret");
  assert.equal(save.form.effort, "low");
  assert.equal(save.form.speech_mode, "open");
  assert.equal(save.form.speech_url, "http://127.0.0.1:18000/v1");
  assert.equal(save.form.max_output_tokens, 8192);
  assert.equal(save.form.key_present, undefined);
  ui.send("connected", { who: "custom", state: fixture() });
  ui.click("account");
  assert.equal(ui.find("api-key").value, "");
  assert.equal(ui.find("api-speech_key").value, "");
  ui.close();
});

test("changing the endpoint URL requires entering its API key again", () => {
  const ui = mount();
  ui.click("account");
  assert.equal(ui.find("api-save").disabled, false);
  ui.input("api-url", "https://other.example/v1");
  assert.equal(ui.find("api-save").disabled, true);
  ui.input("api-key", "unit-test-new-key");
  assert.equal(ui.find("api-save").disabled, false);
  ui.close();
});

test("connection check is explicit, does not save, and distinguishes reachability from inference", () => {
  const ui = mount();
  ui.click("account");
  ui.click("api-test");
  const sent = ui.messages.findLast((m) => m.do === "test-custom");
  assert.equal(sent.speech, false);
  assert.equal(ui.messages.some((m) => m.do === "save-custom"), false);
  ui.send("custom-tested", { result: { ok: true, model_listed: true, speech: false } });
  assert.match(ui.find("api-feedback").textContent, /尚未验证实际生成/);
  ui.input("api-model", "different-model");
  assert.equal(ui.find("api-feedback").textContent, "");
  ui.close();
});

test("hands-free uses transcription without navigating to a cloud Live account", () => {
  const ui = mount();
  ui.click("mode-open");
  assert.ok(ui.messages.some((m) => m.do === "set" && m.id === "mode" && m.value === "open"));
  assert.equal(ui.document.getElementById("f-api"), null);
  assert.equal(ui.document.getElementById("api-save"), null);
  ui.close();
});

test("hands-free without transcription opens the speech configuration form", () => {
  const state = fixture();
  state.talk.speech_configured = false;
  state.talk.typing_only = true;
  state.custom.speech_mode = "off";
  const ui = mount(state);
  ui.click("mode-open");
  ui.find("api-speech_mode");
  assert.equal(ui.find("speech-options").open, true);
  assert.equal(ui.messages.some((m) => m.do === "set" && m.id === "mode"), false);
  ui.close();
});

test("an error retains the filled form and is displayed inline", () => {
  const ui = mount();
  ui.click("account");
  ui.input("api-model", "edited-model");
  ui.click("api-save");
  ui.send("failed", { why: "Test service is unavailable" });
  assert.equal(ui.find("api-model").value, "edited-model");
  assert.match(ui.find("api-error").textContent, /unavailable/);
  assert.equal(ui.find("api-save").disabled, false);
  ui.close();
});

test("show status island sends the recovery command", () => {
  const state = fixture();
  state.status.hidden = true;
  const ui = mount(state);
  assert.match(ui.find("app-status").textContent, /隐藏/);
  ui.click("show-status");
  assert.equal(ui.messages.findLast((m) => m.do === "show-status").do, "show-status");
  ui.close();
});

test("API metadata is inserted as text, not executable HTML", () => {
  const state = fixture();
  const text = "<img src=x onerror='window.injected=true'>";
  state.custom.model = text;
  const ui = mount(state);
  ui.click("account");
  assert.equal(ui.find("api-model").value, text);
  assert.equal(ui.document.querySelector(".api-form img"), null);
  assert.equal(ui.dom.window.injected, undefined);
  ui.close();
});

test("live status updates preserve the custom form and never replace an entered key", () => {
  const ui = mount();
  ui.send("status", { status: { running: true, paused: false, hidden: false, listening: true } });
  assert.match(ui.find("app-status").textContent, /聆听/);
  ui.click("account");
  ui.input("api-key", "unit-test-draft");
  const field = ui.find("api-key");
  ui.send("status", { status: { running: true, paused: true, hidden: false } });
  assert.equal(ui.find("api-key"), field);
  assert.equal(field.value, "unit-test-draft");
  ui.close();
});

test("English account settings and speech labels are complete", () => {
  const state = fixture();
  state.lang = "en";
  const ui = mount(state);
  ui.click("account");
  assert.match(ui.document.body.textContent, /Custom API/);
  assert.match(ui.document.body.textContent, /Speech transcription/);
  assert.match(ui.document.body.textContent, /Save and use/);
  assert.doesNotMatch(ui.find("page").textContent, /\bundefined\b/);
  ui.close();
});

test("saved tasks and a resume action update in place as speech interrupts work", () => {
  const ui = mount();
  assert.equal(ui.find("resume-task").hidden, true);
  ui.send("status", { status: { running: true, paused: false, hidden: false, interrupted: true, suspended: 2, resume_name: "整理文件" } });
  assert.match(ui.find("app-status").textContent, /已暂停/);
  assert.equal(ui.find("resume-task").hidden, false);
  assert.equal(ui.find("saved-task-name").textContent, "整理文件");
  ui.click("resume-task");
  assert.ok(ui.messages.some((m) => m.do === "resume-task"));
  ui.send("status", { status: { running: true, paused: false, hidden: false, interrupted: false, suspended: 0, resume_name: null } });
  assert.equal(ui.find("resume-task").hidden, true);
  ui.close();
});

test("saved task status cannot inject HTML or erase a draft API key", () => {
  const ui = mount();
  ui.click("account");
  ui.input("api-key", "unit-test-draft");
  const key = ui.find("api-key");
  ui.send("status", { status: { running: true, interrupted: true, suspended: 1, resume_name: "<img src=x onerror='window.injected=true'>" } });
  assert.equal(ui.find("api-key"), key);
  assert.equal(key.value, "unit-test-draft");
  assert.equal(ui.dom.window.injected, undefined);
  ui.close();
});

test("task list shows actual saved titles and clearing requires confirmation", () => {
  const state = fixture();
  state.status = { running: true, interrupted: true, suspended: 2, resume_name: "原任务", saved_tasks: ["打开QQ", "整理文件"] };
  const ui = mount(state);
  assert.equal(ui.find("task-controls").hidden, false);
  assert.match(ui.find("task-count").textContent, /2/);
  assert.equal(ui.find("task-list").children.length, 2);
  ui.click("clear-tasks");
  assert.equal(ui.messages.some((m) => m.do === "clear-tasks"), false);
  ui.click("no");
  assert.equal(ui.messages.some((m) => m.do === "clear-tasks"), false);
  ui.click("clear-tasks");
  ui.send("status", { status: state.status });
  ui.click("yes");
  assert.ok(ui.messages.some((m) => m.do === "clear-tasks" && m.confirmed === true));
  ui.close();
});

test("live task titles are rendered as text and disappear when the queue is cleared", () => {
  const ui = mount();
  ui.send("status", { status: { running: true, interrupted: true, suspended: 1, saved_tasks: ["<img src=x onerror='window.injected=true'>"], resume_name: "任务" } });
  assert.equal(ui.find("task-list").children.length, 1);
  assert.equal(ui.find("task-list").querySelector("img"), null);
  assert.equal(ui.dom.window.injected, undefined);
  ui.send("status", { status: { running: true, interrupted: false, suspended: 0, saved_tasks: [], resume_name: null } });
  assert.equal(ui.find("task-controls").hidden, true);
  assert.equal(ui.find("task-list").children.length, 0);
  ui.close();
});

test("API service errors show status and require an explicit retry action", () => {
  const ui=mount();
  const status={running:true,interrupted:true,voice_error:"gpt-6.1-sol API HTTP 503",voice_retry_available:true,suspended:0};
  ui.send("status",{status});
  assert.equal(ui.find("voice-api-error").hidden,false);
  assert.match(ui.find("voice-api-message").textContent,/503/);
  assert.match(ui.find("app-status").textContent,/API/);
  assert.equal(ui.messages.some(m=>m.do==="retry-voice"),false);
  ui.click("retry-voice");
  assert.ok(ui.messages.some(m=>m.do==="retry-voice" && m.confirmed===true));
  ui.send("status",{status:{...status,voice_error:null,voice_retry_available:false}});
  assert.equal(ui.find("voice-api-error").hidden,true);
  ui.close();
});

test("API error updates do not replace a partially edited provider form", () => {
  const ui=mount();
  ui.click("account");ui.input("api-model","edited-model");
  const model=ui.find("api-model");
  ui.send("status",{status:{running:true,interrupted:true,voice_error:"HTTP 503",voice_retry_available:true}});
  assert.equal(ui.find("api-model"),model);
  assert.equal(model.value,"edited-model");
  ui.close();
});

test("incremental Live phases are localized and change in place without creating tasks", () => {
  for (const lang of ["zh", "en"]) {
    const state = fixture(); state.lang = lang;
    const ui = mount(state);
    const phases = lang === "zh"
      ? { listening: "实时聆听中", waiting: "正在听，等待明确指令", working: "边听边做", correcting: "已暂停，正在修正任务" }
      : { listening: "Live listening", waiting: "Listening; waiting for a clear instruction", working: "Listening and working", correcting: "Paused; updating your request" };
    const label = ui.find("app-status");
    for (const [live_phase, expected] of Object.entries(phases)) {
      ui.send("status", { status: { running: true, listening: true, live_phase, request_version: 3, first_action_ms: 120 } });
      assert.equal(ui.find("app-status"), label);
      assert.equal(label.textContent, expected);
    }
    assert.equal(ui.messages.some((m) => ["resume-task", "clear-tasks", "retry-voice"].includes(m.do)), false);
    ui.close();
  }
});

test("live progress cannot erase the independent voice draft or hide a connection failure", () => {
  const ui = mount(); ui.click("live-settings");
  ui.find("live-incremental-info");
  ui.input("live-key", "unit-test-private-draft");
  const key = ui.find("live-key");
  ui.send("status", { status: { running: true, listening: true, live_phase: "correcting", request_version: 9 } });
  assert.equal(ui.find("live-key"), key);
  assert.equal(key.value, "unit-test-private-draft");
  ui.close();
  const home = mount();
  home.send("status", { status: { running: true, offline: true, live_phase: "working" } });
  assert.match(home.find("app-status").textContent, /连接中断/);
  home.close();
});
