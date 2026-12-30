const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { test } = require("node:test");
const { JSDOM, VirtualConsole } = require("jsdom");
const html = fs.readFileSync(path.join(__dirname, "../../assets/settings.html"), "utf8");

function fixture(variant = "A") {
  return {
    first: false, page: "", lang: "zh", work: "custom", hear: "deepseek",
    ball: { anchor: "top_center", offset_x: 0, offset_y: 0, scale: 1, style: "default", icon: "", tray: "always", remembered: false },
    build: { variant }, speech_status: { paused: false, voice_error: null, suspended: 0, resume_name: null },
    service: { work: "manual", hear: "" },
    services: [{ id: "manual", name: "My gateway", url: "https://gateway.example/v1", host: "gateway.example", key: true, tail: "test", work: "gpt-6.1-sol", hear: "", full: { work: "", hear: "" }, after: { work: null, hear: null }, format: "responses", key_header: "api-key", max_output_tokens: 8192, effort: "low", speech_protocol: "form", backup: false, local: false }],
    acc: { plan: null, api: null, deepseek: { tail: "test" } },
    rows: [
      { id: "speed", name: "speed", value: "normal", options: [["normal", "normal"], ["fast", "quick"]] },
      { id: "pointer", name: "pointer", value: "fast", options: [["slow", "slow"], ["fast", "fast"]] },
      ...["deepseek", "custom"].map((side) => ({ id: "speed-" + side, name: "speed", value: "normal", options: [["normal", "normal"], ["fast", "quick"]] })),
      ...["deepseek", "custom"].map((side) => ({ id: "precise-" + side, name: "precise", value: "off", options: [["off", "off"], ["on", "on"]] })),
      { id: "relay-summaries", name: "relay-summaries", value: "off", options: [["off", "off"], ["on", "on"]] },
    ],
    talk: { mode: "key", key: "f8", name: "F8", mic: "", mics: ["Fixture microphone"] },
    prefs: { lines: [], most: 3000, log: false },
  };
}
function mount(initial = fixture()) {
  const messages = [], errors = [];
  let bridge;
  const log = new VirtualConsole();
  log.on("jsdomError", (error) => errors.push(error.message));
  const dom = new JSDOM(html, {
    url: "https://sayhand.invalid/", runScripts: "dangerously", pretendToBeVisual: true, virtualConsole: log,
    beforeParse(window) {
      bridge = new window.EventTarget();
      bridge.postMessage = (message) => messages.push(JSON.parse(JSON.stringify(message)));
      window.chrome = { webview: bridge };
      window.HTMLCanvasElement.prototype.getContext = () => ({ measureText: (text) => ({ width: [...text].length * 8 }) });
      window.HTMLElement.prototype.scrollIntoView = function () {};
    },
  });
  const send = (say, rest = {}) => bridge.dispatchEvent(new dom.window.MessageEvent("message", { data: { say, ...rest } }));
  send("state", { state: structuredClone(initial) });
  const find = (id) => { const node = dom.window.document.getElementById(id); assert.ok(node, id); return node; };
  const click = (id) => find(id).click();
  const input = (id, value, kind = "input") => { const node = find(id); node.value = value; node.dispatchEvent(new dom.window.Event(kind, { bubbles: true })); };
  return { dom, messages, send, find, click, input, close() { assert.deepEqual(errors, []); dom.window.close(); } };
}
function edit(ui) { ui.click("work"); ui.click("edit-manual"); }

test("saving a manual service sends options without a capability sample", () => {
  const ui = mount(); edit(ui);
  ui.input("c-model", "gpt-6.1-sol");
  ui.input("c-format", "chat", "change");
  ui.input("c-effort", "low", "change");
  ui.input("c-key_header", "api-key");
  ui.input("c-max_output_tokens", "4096");
  ui.click("try");
  const saved = ui.messages.findLast((m) => m.do === "use");
  assert.equal(saved.model, "gpt-6.1-sol");
  assert.deepEqual(saved.options, { format: "chat", coordinates: null, key_header: "api-key", max_output_tokens: 4096, effort: "low", speech_protocol: "form", backup: false });
  assert.equal(ui.messages.some((m) => m.do === "test"), false);
  ui.close();
});
test("a paid capability sample requires explicit consent and a press", () => {
  const ui = mount(); edit(ui);
  assert.equal(ui.find("detect-service").disabled, true);
  ui.click("detect-service");
  assert.equal(ui.messages.some((m) => m.do === "test"), false);
  ui.click("probe-consent");
  assert.equal(ui.find("detect-service").disabled, false);
  ui.click("detect-service");
  const sent = ui.messages.findLast((m) => m.do === "test");
  assert.equal(sent.confirmed, true);
  assert.equal(ui.messages.filter((m) => m.do === "test").length, 1);
  assert.equal(ui.messages.some((m) => m.do === "use"), false);
  ui.close();
});
test("all text protocols and reasoning choices remain manually selectable", () => {
  const ui = mount(); edit(ui);
  assert.deepEqual([...ui.find("c-format").options].map((x) => x.value), ["responses", "chat", "messages", "generate_content", "auto"]);
  assert.ok([...ui.find("c-effort").options].some((x) => x.value === "low"));
  assert.equal(ui.find("c-key_header").value, "api-key");
  ui.close();
});
test("speech settings are independent and preserve a manual local backup", () => {
  const s = fixture(); s.page = "hear"; s.hear = "custom"; s.service.hear = "manual"; s.services[0].hear = "asr"; s.services[0].backup = true;
  const ui = mount(s); ui.click("edit-manual");
  assert.equal(ui.find("c-speech_protocol").value, "form");
  assert.equal(ui.find("c-backup").checked, true);
  ui.input("c-model", "sensevoice-int8-zh-en");
  ui.click("try");
  assert.equal(ui.messages.findLast((m) => m.do === "use").side, "hear");
  assert.equal(ui.messages.findLast((m) => m.do === "use").options.backup, true);
  assert.equal(ui.messages.some((m) => m.do === "test"), false);
  ui.close();
});
test("background speech errors preserve an entered service draft and key", () => {
  const ui = mount(); edit(ui);
  ui.input("c-key", "unit-test-private-draft");
  const key = ui.find("c-key");
  ui.send("speech-status", { status: { paused: true, voice_error: "<img src=x onerror=alert(1)>", suspended: 2 } });
  assert.equal(ui.find("c-key"), key);
  assert.equal(key.value, "unit-test-private-draft");
  assert.equal(ui.dom.window.document.querySelector("img"), null);
  ui.close();
});
test("speech failures offer explicit listening without retransmission", () => {
  const s = fixture(); s.speech_status = { paused: true, voice_error: "ASR HTTP 404", suspended: 0 };
  const ui = mount(s);
  assert.match(ui.find("speech-error").textContent, /404/);
  ui.click("resume-listening");
  assert.ok(ui.messages.some((m) => m.do === "resume-listening"));
  assert.equal(ui.messages.some((m) => m.do === "test"), false);
  ui.close();
});
test("A and B builds label execution behavior and only B exposes saved tasks", () => {
  for (const variant of ["A", "B"]) {
    const s = fixture(variant); s.speech_status = { paused: true, suspended: 2, resume_name: "原任务" };
    const ui = mount(s);
    assert.match(ui.find("build-variant").textContent, new RegExp("^" + variant));
    if (variant === "A") assert.equal(ui.dom.window.document.getElementById("resume-saved"), null);
    else {
      ui.click("resume-saved");
      assert.ok(ui.messages.some((m) => m.do === "resume-saved"));
      ui.click("clear-saved");
      assert.equal(ui.messages.some((m) => m.do === "clear-saved"), false);
      ui.click("confirm-clear-saved");
      assert.ok(ui.messages.some((m) => m.do === "clear-saved" && m.confirmed));
    }
    ui.close();
  }
});
test("precise clicking and speed controls remain available", () => {
  const ui = mount(); ui.click("work");
  assert.ok(ui.dom.window.document.querySelector('[id^="precise-custom"]'));
  assert.ok(ui.dom.window.document.querySelector('[id^="speed-custom"]'));
  ui.close();
});
test("online summaries stay off by default and appear only beside custom action controls", () => {
  const ui = mount();
  assert.equal(ui.dom.window.document.getElementById("relay-summaries-setting"), null);
  ui.click("hear");
  assert.equal(ui.dom.window.document.getElementById("relay-summaries-setting"), null);
  ui.click("back"); ui.click("work");
  assert.equal(ui.find("relay-summaries-off").getAttribute("aria-pressed"), "true");
  const option = ui.find("relay-summaries-setting");
  assert.match(option.textContent, /联网生成使用摘要/);
  assert.match(ui.find("relay-summaries-note").textContent, /所有第三方.*本地简要记录.*任务结束.*额外发送请求.*可能计费.*明确要求记住.*偏好/);
  assert.equal(option.previousElementSibling.querySelector('[id^="precise-custom"]') !== null, true);
  assert.equal(option.querySelector('[role="group"]').getAttribute("aria-describedby"), "relay-summaries-note");
  assert.equal(ui.messages.some((m) => ["set", "test", "use"].includes(m.do)), false);
  ui.close();
});
test("the summary switch is shared across custom action services and never runs a test", () => {
  const s = fixture();
  s.services.push({ ...s.services[0], id: "second", name: "Another gateway" });
  const ui = mount(s); ui.click("work"); ui.click("relay-summaries-on");
  assert.deepEqual(ui.messages.findLast((m) => m.do === "set"), { do: "set", id: "relay-summaries", value: "on" });
  ui.click("s-second");
  assert.equal(ui.find("relay-summaries-on").getAttribute("aria-pressed"), "true");
  assert.equal(ui.dom.window.document.querySelectorAll("#relay-summaries-setting").length, 1);
  ui.click("relay-summaries-off");
  assert.equal(ui.messages.findLast((m) => m.do === "set").value, "off");
  assert.equal(ui.messages.some((m) => ["test", "use"].includes(m.do)), false);
  ui.close();
});
test("the summary setting explains local records, extra charges and explicit preferences in English", () => {
  const s = fixture(); s.lang = "en";
  const ui = mount(s); ui.click("work");
  assert.match(ui.find("relay-summaries-setting").textContent, /Online usage summaries/);
  assert.match(ui.find("relay-summaries-note").textContent, /Shared by all custom action services.*brief local records.*extra request.*may cost money.*explicitly ask to remember.*unaffected/);
  ui.click("relay-summaries-on");
  assert.equal(ui.messages.findLast((m) => m.do === "set").id, "relay-summaries");
  ui.close();
});
test("English service configuration and recovery controls are translated", () => {
  const s = fixture("B"); s.lang = "en"; s.speech_status = { paused: true, voice_error: "ASR HTTP 503", suspended: 1, resume_name: "Original" };
  const ui = mount(s);
  assert.equal(ui.find("resume-listening").textContent, "Listen again (no resend)");
  edit(ui);
  assert.match(ui.find("service-advanced").textContent, /Protocol and advanced/);
  assert.match(ui.find("detect-service").textContent, /Detect capabilities/);
  ui.close();
});
test("runtime-only updates show pending settings and a local session without replacing the draft", () => {
  const ui = mount(fixture("B")); edit(ui);
  ui.input("c-key", "unit-test-draft");
  ui.input("c-model", "edited-model");
  const key = ui.find("c-key"), model = ui.find("c-model");
  ui.send("speech-status", { status: { paused: false, user_paused: false, pending: true, local_override: true, suspended: 0, resume_name: null } });
  assert.equal(ui.find("c-key"), key);
  assert.equal(ui.find("c-model"), model);
  assert.equal(key.value, "unit-test-draft");
  assert.equal(model.value, "edited-model");
  assert.equal(ui.find("settings-pending").hidden, false);
  assert.match(ui.find("speech-local").textContent, /本次.*本地.*云端/);
  assert.equal(ui.messages.some((m) => ["test", "use", "set"].includes(m.do)), false);
  ui.close();
});
test("the home speech card truthfully distinguishes a local override from the saved cloud service", () => {
  const ui = mount();
  assert.match(ui.find("hear").textContent, /DeepSeek/);
  ui.send("speech-status", { status: { paused: false, suspended: 0, local_override: true } });
  assert.match(ui.find("hear").textContent, /本地听写/);
  assert.match(ui.find("hear").textContent, /本次启动/);
  ui.send("speech-status", { status: { paused: false, suspended: 0, local_override: false } });
  assert.match(ui.find("hear").textContent, /DeepSeek/);
  ui.close();
});
test("B shows exact counts and a short plain-text title and invalidates stale cancellation consent", () => {
  const s = fixture("B"), title = "<img src=x onerror=alert(1)>🙂".repeat(10);
  s.speech_status = { paused: false, suspended: 3, resume_name: title };
  const ui = mount(s);
  assert.match(ui.find("saved-count").textContent, /3/);
  assert.ok(Array.from(ui.find("saved-title").textContent).length <= 40);
  assert.ok(ui.find("saved-title").textContent.endsWith("…"));
  assert.equal(ui.dom.window.document.querySelector("img"), null);
  ui.click("clear-saved");
  assert.ok(ui.find("confirm-clear-saved"));
  ui.send("speech-status", { status: { paused: false, suspended: 4, resume_name: "另一件任务" } });
  assert.equal(ui.dom.window.document.getElementById("confirm-clear-saved"), null);
  ui.click("resume-saved");
  const resume = ui.messages.findLast((m) => m.do === "resume-saved");
  assert.equal(resume.expected_suspended, 4);
  assert.equal(resume.expected_resume_name, "另一件任务");
  ui.click("clear-saved"); ui.click("confirm-clear-saved");
  const clear = ui.messages.findLast((m) => m.do === "clear-saved");
  assert.deepEqual([clear.confirmed, clear.expected_suspended, clear.expected_resume_name], [true, 4, "另一件任务"]);
  ui.close();
});
test("a user pause is distinct from an API error and offers no implicit retry", () => {
  const s = fixture("B");
  s.speech_status = { paused: true, user_paused: true, voice_error: null, suspended: 1, resume_name: "当前进度" };
  const ui = mount(s);
  assert.match(ui.find("speech-error").textContent, /由你暂停/);
  assert.equal(ui.find("resume-saved").disabled, true);
  assert.equal(ui.messages.some((m) => ["resume-listening", "resume-saved", "test"].includes(m.do)), false);
  ui.click("resume-listening");
  assert.equal(ui.messages.filter((m) => m.do === "resume-listening").length, 1);
  ui.close();
});
test("old and cancelled capability results cannot overwrite a newer test", () => {
  const ui = mount(); edit(ui); ui.click("probe-consent"); ui.click("detect-service");
  const old = ui.messages.findLast((m) => m.do === "test");
  ui.click("stop");
  ui.click("detect-service");
  const current = ui.messages.findLast((m) => m.do === "test");
  assert.notEqual(current.request_id, old.request_id);
  ui.send("tested", { request_id: old.request_id, ok: true, text: "OLD RESULT", bad: "" });
  assert.equal(ui.dom.window.document.getElementById("got"), null);
  ui.send("tested", { request_id: current.request_id, ok: true, text: "CURRENT RESULT", bad: "" });
  assert.match(ui.find("got").textContent, /CURRENT RESULT/);
  assert.doesNotMatch(ui.find("got").textContent, /OLD RESULT/);
  ui.close();
});
test("a capability timeout is visible, preserves the draft and never resends", () => {
  const ui = mount(); edit(ui); ui.input("c-key", "unit-test-timeout-draft"); ui.click("probe-consent"); ui.click("detect-service");
  const attempt = ui.messages.findLast((m) => m.do === "test");
  ui.dom.window.eval("operationExpired(" + Number(attempt.request_id) + ")");
  assert.match(ui.find("got").textContent, /超时.*未确认.*没有自动重试/);
  assert.equal(ui.find("c-key").value, "unit-test-timeout-draft");
  assert.equal(ui.messages.filter((m) => m.do === "test").length, 1);
  ui.send("tested", { request_id: attempt.request_id, ok: true, text: "LATE SUCCESS", bad: "" });
  assert.doesNotMatch(ui.find("got").textContent, /LATE SUCCESS/);
  ui.close();
});
test("an old account connection failure cannot replace the current account's form", () => {
  const s = fixture(); s.work = ""; s.hear = ""; s.services = []; s.service = { work: "", hear: "" };
  const ui = mount(s);
  ui.click("f-api"); ui.input("key", "unit-test-account-a"); ui.click("connect");
  const old = ui.messages.findLast((m) => m.do === "connect");
  ui.click("back");
  ui.click("f-deepseek"); ui.input("key", "unit-test-account-b"); ui.click("connect");
  const current = ui.messages.findLast((m) => m.do === "connect");
  ui.send("failed", { request_id: old.request_id, why: "OLD ACCOUNT ERROR" });
  ui.send("connected", { request_id: old.request_id, side: "work", who: "api", state: fixture() });
  assert.equal(ui.dom.window.document.getElementById("wrong"), null);
  assert.equal(ui.find("key").value, "unit-test-account-b");
  ui.send("failed", { request_id: current.request_id, why: "CURRENT ACCOUNT ERROR" });
  assert.match(ui.find("wrong").textContent, /CURRENT ACCOUNT ERROR/);
  assert.equal(ui.find("key").value, "unit-test-account-b");
  ui.close();
});
test("B speech settings describe explicit interjections and never create tasks from short words", () => {
  const s = fixture("B"); s.page = "hear";
  const ui = mount(s);
  assert.match(ui.find("smart-voice-rule").textContent, /明确.*先帮我.*普通补充/);
  ui.send("speech-status", { status: { paused: false, suspended: 0, resume_name: null } });
  assert.equal(ui.messages.some((m) => ["resume-saved", "clear-saved", "resume-listening"].includes(m.do)), false);
  ui.close();
});

test("changing the service or model requires fresh sample consent", () => {
  const ui = mount(); edit(ui);
  ui.click("probe-consent");
  assert.equal(ui.find("detect-service").disabled, false);
  ui.input("c-url", "https://other.example/v1");
  assert.equal(ui.find("probe-consent").checked, false);
  assert.equal(ui.find("detect-service").disabled, true);
  ui.click("probe-consent");
  ui.input("c-model", "another-model");
  assert.equal(ui.find("probe-consent").checked, false);
  assert.equal(ui.messages.some((m) => m.do === "test"), false);
  ui.close();
});
test("a save error is tied to that save and keeps the entered service fields", () => {
  const ui = mount(); edit(ui); ui.input("c-key", "unit-test-save-draft"); ui.click("try");
  const save = ui.messages.findLast((m) => m.do === "use");
  ui.send("tested", { request_id: Number(save.request_id) - 1, ok: true, text: "UNRELATED RESULT" });
  assert.equal(ui.dom.window.document.getElementById("got"), null);
  ui.send("tested", { request_id: save.request_id, ok: false, text: "Fixture could not be saved", bad: "url" });
  assert.match(ui.find("got").textContent, /could not be saved/);
  assert.equal(ui.find("c-key").value, "unit-test-save-draft");
  assert.equal(ui.find("try").disabled, false);
  assert.equal(ui.messages.some((m) => m.do === "test"), false);
  ui.close();
});
test("a full state refresh preserves the service DOM and updates runtime notices", () => {
  const s = fixture("B"), ui = mount(s); edit(ui); ui.input("c-model", "unsaved-model");
  const input = ui.find("c-model");
  const next = fixture("B"); next.speech_status = { paused: false, pending: true, suspended: 1, resume_name: "新任务" };
  ui.send("state", { state: next });
  assert.equal(ui.find("c-model"), input);
  assert.equal(input.value, "unsaved-model");
  assert.equal(ui.find("settings-pending").hidden, false);
  assert.match(ui.find("saved-title").textContent, /新任务/);
  ui.close();
});

test("an explicit local runtime remains visibly available when saved cloud speech is off", () => {
  const s = fixture(); s.hear = ""; s.speech_status = { paused: false, local_override: true, suspended: 0 };
  const ui = mount(s);
  assert.match(ui.find("hear").textContent, /本地听写/);
  assert.equal(ui.find("mic").classList.contains("dim"), false);
  assert.equal(ui.messages.some((m) => ["set", "pick", "use", "test"].includes(m.do)), false);
  ui.close();
});

test("manual click units preview and save independently of the API format and speech", () => {
  const ui = mount(); edit(ui);
  assert.match(ui.find("coordinate-note").textContent, /未校准.*800, 450/);
  ui.input("c-coordinates", "thousandths", "change");
  assert.match(ui.find("coordinate-note").textContent, /500, 500/);
  ui.input("c-format", "chat", "change");
  ui.click("try");
  const msg = ui.messages.findLast((m) => m.do === "use");
  assert.equal(msg.options.coordinates, "thousandths");
  assert.equal(msg.options.format, "chat");
  assert.equal(ui.messages.some((m) => m.do === "test"), false);
  ui.close();
  const s = fixture();
  s.services[0].coordinates = "pixels";
  s.services[0].format = "generate_content";
  s.lang = "en";
  const next = mount(s); edit(next);
  assert.equal(next.find("c-coordinates").value, "pixels");
  assert.match(next.find("coordinate-note").textContent, /Center.*800, 450/);
  next.input("c-coordinates", "auto", "change");
  assert.match(next.find("coordinate-note").textContent, /Uncalibrated.*500, 500/);
  next.close();
});
test("only a matching model and protocol show a measured click grid", () => {
  const s = fixture();
  s.services[0].measured = { format: "responses", reliable: true, units: "thousandths" };
  const ui = mount(s); edit(ui);
  assert.match(ui.find("coordinate-note").textContent, /检测结果.*500, 500/);
  ui.input("c-format", "messages", "change");
  assert.match(ui.find("coordinate-note").textContent, /未校准.*800, 450/);
  ui.input("c-model", "new-visual-model");
  ui.input("c-format", "responses", "change");
  assert.match(ui.find("coordinate-note").textContent, /未校准/);
  ui.click("probe-consent"); ui.click("detect-service");
  const test = ui.messages.findLast((m) => m.do === "test");
  ui.send("tested", { request_id: test.request_id, ok: true, text: "OK", measured: s.services[0].measured });
  assert.match(ui.find("coordinate-note").textContent, /检测结果.*500, 500/);
  ui.input("c-url", "https://different.example/v1");
  assert.match(ui.find("coordinate-note").textContent, /未校准/);
  ui.close();
});

test('home has one quiet entry and the options stay on a child page', () => {
  const ui = mount();
  assert.equal(ui.find('ball-options').textContent, '悬浮球与托盘');
  assert.equal(ui.dom.window.document.getElementById('ball-anchor'), null);
  ui.click('ball-options');
  assert.equal(ui.find('ball-save').disabled, true);
  assert.deepEqual([...ui.find('ball-anchor').options].map(x => x.value), ['top_left', 'top_center', 'top_right', 'bottom_left', 'bottom_center', 'bottom_right']);
  assert.deepEqual([...ui.find('ball-tray').options].map(x => x.value), ['always', 'active', 'never']);
  assert.deepEqual([...ui.find('ball-style').options].map(x => x.value), ['default', 'mono']);
  assert.equal(ui.dom.window.document.getElementById('ball-display').tagName, 'P');
  assert.equal(ui.dom.window.document.getElementById('ball-status_file'), null);
  assert.match(ui.find('ball-recovery').textContent, /再次启动.*显示小球.*打开设置/);
  assert.equal(ui.messages.some(m => ['ball-set', 'ball-reset', 'test', 'models', 'connect', 'hear'].includes(m.do)), false);
  ui.click('back');
  assert.ok(ui.find('ball-options'));
  ui.close();
});

test('signed offsets and percentage scale save only edited fields', () => {
  const ui = mount(); ui.click('ball-options');
  ui.input('ball-offset_x', '-32768');
  ui.input('ball-offset_y', '32768');
  ui.input('ball-scale', '65');
  ui.input('ball-anchor', 'bottom_right', 'change');
  ui.click('ball-save');
  const saved = ui.messages.findLast(m => m.do === 'ball-set');
  assert.deepEqual(saved.changes, { offset_x: -32768, offset_y: 32768, scale: .65, anchor: 'bottom_right' });
  assert.equal('display' in saved.changes, false);
  assert.equal('status_file' in saved.changes, false);
  assert.equal('icon' in saved.changes, false);
  assert.equal(ui.find('ball-anchor').disabled, true);
  ui.send('ball-saved', { request_id: saved.request_id, ok: true, ball: { ...fixture().ball, ...saved.changes } });
  assert.equal(ui.find('ball-anchor').disabled, false);
  assert.equal(ui.find('ball-save').disabled, true);
  assert.match(ui.find('ball-feedback').textContent, /已保存/);
  ui.close();
});

test('a concurrent drag refresh preserves the draft DOM and latest untouched position', () => {
  const ui = mount(); ui.click('ball-options');
  ui.input('ball-style', 'mono', 'change');
  const draft = ui.find('ball-style');
  const next = fixture(); next.ball.offset_x = 210; next.ball.offset_y = -20; next.ball.remembered = true;
  ui.send('state', { state: next });
  assert.equal(ui.find('ball-style'), draft);
  assert.equal(draft.value, 'mono');
  assert.equal(ui.find('ball-offset_x').value, '210');
  assert.equal(ui.find('ball-offset_y').value, '-20');
  assert.match(ui.find('ball-display').textContent, /已记住/);
  ui.click('ball-save');
  assert.deepEqual(ui.messages.findLast(m => m.do === 'ball-set').changes, { style: 'mono' });
  ui.close();
});

test('reset sends no stale fields, restores following and retains other unsaved appearance changes', () => {
  const state = fixture(); state.ball.remembered = true; state.ball.anchor = 'bottom_left'; state.ball.offset_x = 44;
  const ui = mount(state); ui.click('ball-options');
  ui.input('ball-offset_x', '12'); ui.input('ball-scale', '85');
  ui.click('ball-reset');
  const reset = ui.messages.findLast(m => m.do === 'ball-reset');
  assert.equal('changes' in reset, false);
  ui.send('ball-saved', { request_id: reset.request_id, ok: true, ball: fixture().ball });
  assert.equal(ui.find('ball-anchor').value, 'top_center');
  assert.equal(ui.find('ball-offset_x').value, '0');
  assert.equal(ui.find('ball-scale').value, '85');
  assert.match(ui.find('ball-display').textContent, /跟随当前/);
  ui.click('ball-save');
  assert.deepEqual(ui.messages.findLast(m => m.do === 'ball-set').changes, { scale: .85 });
  ui.close();
});

test('invalid offsets and scale cannot be submitted', () => {
  for (const [key, value] of [['offset_x', '32769'], ['offset_y', '-32769'], ['offset_x', '1.5'], ['offset_x', ''], ['scale', '64'], ['scale', '151'], ['scale', '100.5'], ['scale', '1e2']]) {
    const ui = mount(); ui.click('ball-options'); ui.input('ball-' + key, value);
    assert.equal(ui.find('ball-save').disabled, true, key + '=' + value);
    assert.match(ui.find('ball-feedback').textContent, /整数/);
    ui.click('ball-save');
    assert.equal(ui.messages.some(m => m.do === 'ball-set'), false);
    ui.close();
  }
});

test('PNG paths are explicit, local and clearable', () => {
  const s = fixture(); s.ball.icon = 'old.png';
  const ui = mount(s); ui.click('ball-options');
  for (const invalid of ['https://example.invalid/icon.png', 'icon.jpg', 'relative.svg', '\\\\server\\icon.png', '//server/icon.png']) {
    ui.input('ball-icon', invalid);
    assert.equal(ui.find('ball-save').disabled, true);
  }
  ui.input('ball-icon', 'icons/My custom.PNG'); ui.click('ball-save');
  const save = ui.messages.findLast(m => m.do === 'ball-set');
  assert.deepEqual(save.changes, { icon: 'icons/My custom.PNG' });
  ui.send('ball-saved', { request_id: save.request_id, ok: true, ball: { ...s.ball, icon: 'icons/My custom.PNG' } });
  ui.input('ball-icon', ''); ui.click('ball-save');
  assert.deepEqual(ui.messages.findLast(m => m.do === 'ball-set').changes, { icon: '' });
  assert.equal(ui.messages.some(m => ['test', 'connect', 'models'].includes(m.do)), false);
  ui.close();
});

test('save errors stay plain text and retain the patch for a manual retry', () => {
  const ui = mount(); ui.click('ball-options'); ui.input('ball-tray', 'never', 'change'); ui.click('ball-save');
  const saved = ui.messages.findLast(m => m.do === 'ball-set');
  ui.send('ball-saved', { request_id: saved.request_id, ok: false, why: '<img src=x onerror=alert(1)>', ball: fixture().ball });
  assert.equal(ui.find('ball-tray').value, 'never');
  assert.equal(ui.find('ball-feedback').textContent, '<img src=x onerror=alert(1)>');
  assert.equal(ui.dom.window.document.querySelector('img'), null);
  assert.equal(ui.messages.filter(m => m.do === 'ball-set').length, 1);
  ui.click('ball-save');
  assert.equal(ui.messages.filter(m => m.do === 'ball-set').length, 2);
  ui.close();
});

test('returning a control to its current value leaves no patch', () => {
  const ui = mount(); ui.click('ball-options');
  ui.input('ball-offset_x', '4'); ui.input('ball-offset_x', '0');
  assert.equal(ui.find('ball-save').disabled, true);
  ui.click('back');
  assert.equal(ui.messages.some(m => m.do === 'ball-set'), false);
  ui.close();
});

test('English text and a direct ball route work without exposing a monitor identifier', () => {
  const s = fixture(); s.lang = "en"; s.page = 'ball'; s.ball.remembered = true;
  const ui = mount(s);
  assert.match(ui.dom.window.document.querySelector('h1').textContent, /Ball & tray/);
  assert.equal(ui.find('ball-scale').value, '100');
  assert.match(ui.find('ball-recovery').textContent, /start SayHand again.*show it.*open settings/);
  assert.match(ui.find('ball-display').textContent, /remembered display/);
  assert.match(ui.find('ball-icon').placeholder, /PNG/);
  assert.equal(ui.find('ball-anchor').options.length, 6);
  ui.close();
});

test('a reply from an older visit cannot clear or overwrite a newer patch', () => {
  const ui = mount(); ui.click('ball-options'); ui.input('ball-style', 'mono', 'change'); ui.click('ball-save');
  const old = ui.messages.findLast(m => m.do === 'ball-set');
  ui.click('back'); ui.click('ball-options'); ui.input('ball-tray', 'never', 'change');
  ui.send('ball-saved', { request_id: old.request_id, ok: true, ball: { ...fixture().ball, offset_x: 999, style: 'mono' } });
  assert.equal(ui.find('ball-offset_x').value, '0');
  assert.equal(ui.find('ball-tray').value, 'never');
  ui.click('ball-save');
  assert.deepEqual(ui.messages.findLast(m => m.do === 'ball-set').changes, { tray: 'never' });
  ui.close();
});

test("B speech and drag notifications do not wipe a pending layout draft", () => {
  const s = fixture("B"), ui = mount(s);
  ui.click("ball-options");
  ui.input("ball-scale", "115");
  const field = ui.find("ball-scale");
  ui.send("speech-status", {status: {paused: false, suspended: 1, resume_name: "整理笔记"}});
  s.ball.offset_y = 36;
  ui.send("state", { state: s });
  assert.equal(ui.find("ball-scale"), field);
  assert.equal(field.value, "115");
  assert.equal(ui.find("ball-offset_y").value, "36");
  ui.click("ball-save");
  assert.deepEqual(ui.messages.findLast(x => x.do === "ball-set").changes, {scale: 1.15});
  ui.close();
});
