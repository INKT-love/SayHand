//! The program with its interface: the icon beside the clock, the ball at the top of the screen and the settings window live as long as the
//! program does. What does the work comes and goes behind them: it starts anew whenever something was changed that it has to know from the
//! beginning, so the user never has to restart anything.
use crate::accounts::{self, Accounts};
use crate::agent::Ev;
use crate::ball::{Ball, Engine, Wish};
use crate::config::{Ball as BallOptions, Config, TrayMode};
#[path = "ball_status.rs"]
mod status;
use crate::console_input::Typed;
use crate::input_hook::GuardEv;
use crate::overlay::{Press, StopButton};
use crate::prompts::{Home, read_text};
use crate::trouble::{Cure, Trouble};
use crate::ui::{Face, Front, t};
use crate::{Args, settings_window, tray, ui};
use anyhow::{Context, Result};
use futures_util::FutureExt;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
use windows::Win32::System::Threading::CreateMutexW;
use windows::core::w;

/// So long the work gets to let go of everything.
const LETS_GO: Duration = Duration::from_secs(10);
/// So often the settings file is looked at: the user, or their AI, may have changed it.
const REREAD: Duration = Duration::from_millis(800);

enum Order {
    /// Something was changed. `now`: it cannot wait until the task is done.
    Changed { now: bool },
    Wish(Wish),
    Quit,
}

/// How the user is heard.
#[derive(Clone, Debug, PartialEq)]
pub enum Heard {
    Always,
    /// While this key is held.
    Key(String),
    Typing,
}

/// Whether the user has switched the listening off. It outlives the work, which knows more about it, but may be gone before it can say so.
#[derive(Default)]
struct Switch(AtomicBool);

fn active(face: &Face) -> bool {
    face.question.is_some() || face.lost || face.hears || face.mic || face.bar.as_ref().is_some_and(|b| b.stop || b.moves)
}

impl Switch {
    /// Pressed just now, before anything has come of it.
    fn turn(&self, off: bool) {
        self.0.store(off, Ordering::Relaxed);
    }

    /// Only what is new counts: what the work said before the press may arrive after it.
    fn told(&self, old: &Face, new: &Face) {
        if old.off != new.off {
            self.turn(new.off);
        }
    }

    /// What the work begins with.
    fn args(&self) -> Vec<String> {
        let mut all = vec!["--execute".into()];
        if !self.0.load(Ordering::Relaxed) {
            all.push("--start".into());
        }
        all
    }
}

pub struct App {
    local_speech: Option<String>,
    pending: AtomicBool,
    pub ball: Ball,
    /// Shared by the ball, which knows where its buttons are, and the mouse hook.
    pub buttons: StopButton,
    folder: std::path::PathBuf,
    orders: UnboundedSender<Order>,
    /// Into the work, while there is one.
    work: Mutex<Option<UnboundedSender<Ev>>>,
    face: Mutex<Face>,
    /// The first account was connected just now, so the user is told how to begin, once the settings window is gone.
    fresh: AtomicBool,
    /// The settings file as it was when the work began.
    read: Mutex<String>,
    /// The window leads the user through the first steps. Nothing works until they are done with it.
    guiding: AtomicBool,
    /// The user does not want to see the ball while nothing goes on.
    hidden: AtomicBool,
    /// Nobody is to be listened to. The work begins anew with every change of the settings, and the microphone must not open with it.
    off: Switch,
    heard: Mutex<Heard>,
    tray: AtomicIsize,
    appearance: Mutex<BallOptions>,
    status: status::File,
    pub runtime: tokio::runtime::Handle,
}

impl App {
    pub fn accounts(&self) -> Accounts {
        Accounts(Home(self.folder.clone()))
    }

    /// Nothing listens and nothing works.
    pub fn paused(&self) -> bool {
        !self.running() || !self.face.lock().unwrap().open
    }

    pub fn running(&self) -> bool {
        self.work.lock().unwrap().is_some()
    }

    pub fn hidden(&self) -> bool {
        self.hidden.load(Ordering::Relaxed)
    }

    /// Only the ball: everything else goes on as before.
    pub fn hide(&self, yes: bool) {
        self.hidden.store(yes, Ordering::Relaxed);
        self.ball.hide(yes);
    }

    /// The user sends the ball away. Nobody is listened to by something they cannot see, so that comes to an end first.
    pub fn dismiss(&self) {
        if self.busy() {
            return;
        }
        let (always, held) = {
            let f = self.face.lock().unwrap();
            (f.listens(), f.mic)
        };
        // first this, and it goes without a word
        self.hide(true);
        if always {
            self.pause(true);
        } else if held {
            self.send(Ev::Guard(GuardEv::Halt));
        }
    }

    /// The language that is set, for everything the user reads from now on.
    pub fn speak(&self) {
        ui::speak(self.accounts().lang());
    }

    /// A task is going on. Then the ball is there, whatever the user has chosen.
    pub fn busy(&self) -> bool {
        let f = self.face.lock().unwrap();
        f.question.is_some() || f.suspended != 0 || f.voice_error.is_some() && f.pending_task || f.bar.as_ref().is_some_and(|b| b.stop)
    }

    pub fn speech_status(&self) -> serde_json::Value {
        let f = self.face.lock().unwrap();
        serde_json::json!({"paused":!f.open, "user_paused":f.paused, "voice_error":f.voice_error,
            "pending":self.pending.load(Ordering::Acquire),"local_override":self.local_speech.is_some(),
            "suspended":f.suspended, "resume_name":f.resume_name})
    }

    pub fn resume_saved(&self) { self.send(Ev::ResumeSaved); }
    pub fn clear_saved(&self) { self.send(Ev::ClearSaved); }
    pub fn resume_listening(&self) { self.pause(false); }

    fn speech_fault(&self) -> bool {
        let f = self.face.lock().unwrap();
        f.voice_error.is_some()
    }

    pub fn tray_mode(&self) -> TrayMode {
        self.appearance.lock().unwrap().tray
    }

    pub fn tray_active(&self) -> bool {
        active(&self.face.lock().unwrap())
    }

    pub fn display_changed(&self) {
        self.ball.displays_changed();
    }

    pub fn ball_options(&self) -> BallOptions {
        self.appearance.lock().unwrap().clone()
    }

    fn configure_ball(&self, options: BallOptions) {
        self.ball.configure(options.clone(), self.folder.clone());
        *self.appearance.lock().unwrap() = options;
        self.refresh_tray();
        self.report_status();
        settings_window::refresh();
    }

    fn report_status(&self) {
        let enabled = self.appearance.lock().unwrap().status_file;
        let running = self.running();
        self.status.update(enabled, &self.face.lock().unwrap(), running);
    }

    /// Changing the appearance must not restart the model, the microphone or a running task.
    pub fn apply_ball(&self, edit: impl FnOnce(BallOptions) -> Result<BallOptions>) -> Result<()> {
        let _writer = accounts::SETTINGS_WRITE.lock().unwrap();
        let mut known = self.read.lock().unwrap();
        let path = self.accounts().0.settings();
        let source = read_text(&path)?;
        let (options, next) = edited(&source, edit)?;
        if source != next {
            replace_settings(&path, &source, &next)?;
        }
        // An unrelated edit still belongs to the normal file watcher.
        if *known == source {
            *known = next;
        }
        drop(known);
        self.configure_ball(options);
        Ok(())
    }

    pub fn reset_ball(&self) -> Result<()> {
        self.hide(false);
        self.apply_ball(|old| Ok(BallOptions { anchor: Default::default(), offset_x: 0, offset_y: 0, display: String::new(), ..old }))
    }

    pub fn tray_is(&self, window: isize) {
        self.tray.store(window, Ordering::Relaxed);
    }

    fn refresh_tray(&self) {
        match self.tray.load(Ordering::Relaxed) {
            0 => {}
            h => tray::refresh(h),
        }
    }

    /// What the agent says about itself.
    fn told(&self, f: Front) {
        if let Front::Face(new) = &f {
            let old = std::mem::replace(&mut *self.face.lock().unwrap(), new.clone());
            self.off.told(&old, new);
            if old.open != new.open || old.voice_error != new.voice_error || old.paused != new.paused || old.suspended != new.suspended || old.resume_name != new.resume_name {
                settings_window::refresh_speech();
            }
            self.report_status();
            if old.open != new.open || active(&old) != active(new) {
                self.refresh_tray();
            }
        }
        self.ball.told(f);
    }

    fn send(&self, ev: Ev) {
        if let Some(tx) = &*self.work.lock().unwrap() {
            let _ = tx.send(ev);
        }
    }

    /// What the mouse and keyboard hook has found out.
    pub fn guard(&self, g: GuardEv) {
        if let GuardEv::BallDrag { start, at, done } = g {
            self.ball.drag(start, at, done);
            return;
        }
        let listens = self.face.lock().unwrap().listens();
        let halt = g == GuardEv::Halt;
        if halt {
            // to be seen before anything has come of it
            self.ball.pressed(Press::Stop);
        }
        if let GuardEv::Front(p) = g {
            self.ball.pressed(p);
        }
        self.send(Ev::Guard(g));
        // whoever stops it while it listens all the time does not want to be heard either
        if halt && listens {
            self.pause(true);
        }
    }

    pub fn pause(&self, yes: bool) {
        self.off.turn(yes);
        self.send(Ev::Guard(GuardEv::Session(!yes)));
    }

    /// The work has begun.
    pub fn up(&self, tx: UnboundedSender<Ev>, heard: Heard) {
        *self.heard.lock().unwrap() = heard;
        *self.work.lock().unwrap() = Some(tx);
        self.greet();
        self.report_status();
        self.refresh_tray();
    }

    /// Say how to begin, if that is new to the user and they are looking.
    pub fn greet(&self) {
        if settings_window::is_open() || !self.running() || !self.fresh.swap(false, Ordering::Relaxed) {
            return;
        }
        match &*self.heard.lock().unwrap() {
            Heard::Always => {}
            Heard::Key(k) => self.ball.hint(&t(format!("按住 {k} 说话"), format!("Hold {k} and talk"))),
            Heard::Typing => self.ball.hint(t("点按输入", "Click to type")),
        }
    }

    fn down(&self) {
        *self.work.lock().unwrap() = None;
        *self.face.lock().unwrap() = Face::default();
        self.buttons.set_all(vec![]);
        self.report_status();
        self.refresh_tray();
    }

    /// `page`: which one of the window; "": the first.
    pub fn settings(self: &Arc<Self>, page: &'static str) {
        settings_window::open(self.clone(), page);
    }

    pub fn guiding(&self) -> bool {
        self.guiding.load(Ordering::Relaxed)
    }

    /// The first steps are done, or the user has closed the window: from now on the program works with what there is. `from`: the ball comes
    /// out of the window, see `Ball::from`.
    pub fn guided(&self, from: Option<((f32, f32), f32)>) {
        if !self.guiding.swap(false, Ordering::Relaxed) {
            return;
        }
        if let Some((mid, side)) = from {
            // they have just read how to talk
            self.fresh.store(false, Ordering::Relaxed);
            self.ball.from(mid, side);
        }
        self.changed(true);
    }

    /// The settings are different from now on.
    pub fn changed(&self, now: bool) {
        if let Ok(cfg) = Config::load(&self.accounts().0.settings(), None, None)
            && cfg.ball != self.ball_options()
        {
            self.configure_ball(cfg.ball);
        }
        self.accounts().apply_proxy();
        let _ = self.orders.send(Order::Changed { now });
    }

    pub fn first_account(&self) {
        self.fresh.store(true, Ordering::Relaxed);
    }

    pub fn quit(&self) {
        let _ = self.orders.send(Order::Quit);
    }

    fn wish(self: &Arc<Self>, w: Wish) {
        match w {
            Wish::Line(l) => self.send(Ev::Typed(Typed::Line(l))),
            Wish::Moved { anchor, offset_x, offset_y, display } => {
                if self.apply_ball(|old| Ok(BallOptions { anchor, offset_x, offset_y, display, ..old })).is_err() {
                    self.ball.configure(self.ball_options(), self.folder.clone());
                    ui::note(t("未能保存小球位置，请检查设置文件。", "Could not save the ball position. Check the settings file."));
                }
            }
            Wish::Press(Press::Menu) => self.menu(),
            Wish::Mend(x) => match x.cure() {
                Some(Cure::Settings) => self.settings(self.accounts().page_about(x)),
                Some(Cure::Web(what)) => settings_window::show(what),
                _ => self.send(Ev::Guard(GuardEv::Again)),
            },
            Wish::Press(Press::Mend) if self.speech_fault() => self.settings("hear"),
            Wish::Press(Press::Mend) => self.pause(false),
            Wish::Press(Press::Hide) => self.dismiss(),
            Wish::Press(_) => {}
        }
    }
}

impl App {
    /// The menu of the ball. It needs a window that can take the focus, and that is the one of the icon.
    fn menu(&self) {
        match self.tray.load(Ordering::Relaxed) {
            0 => {}
            h => tray::menu_of_the_ball(h),
        }
    }
}

enum End {
    Quit,
    Again,
    Failed(String),
}

/// One stretch of work, until it fails, something was changed, or the user leaves.
async fn work(app: &Arc<App>, orders: &mut UnboundedReceiver<Order>) -> End {
    let made = || -> Result<_> {
        let home = Home(app.folder.clone());
        *app.read.lock().unwrap() = read_text(&home.settings())?;
        let mut cfg = Config::load(&home.settings(), None, None)?.beside(&home.0);
        accounts::fit(&mut cfg);
        if let Some(id) = &app.local_speech { cfg.use_local_speech(id)?; }
        ui::speak(cfg.lang());
        home.prepare_for(&cfg.provider.name, cfg.provider.api)?;
        let prompts = home.prompts(&cfg.provider.name, cfg.provider.api)?;
        Ok((cfg, prompts))
    };
    let (cfg, prompts) = match made() {
        Ok(x) => x,
        Err(e) => return End::Failed(format!("{e:#}")),
    };
    if app.pending.swap(false, Ordering::AcqRel) { settings_window::refresh_speech(); }
    let args = Args { rest: app.off.args() };
    let run = AssertUnwindSafe(crate::run(cfg, prompts, args, Some(app.clone()))).catch_unwind();
    tokio::pin!(run);
    let (mut again, mut at_once, mut tick) = (false, false, tokio::time::interval(Duration::from_millis(300)));
    let end = loop {
        tokio::select! {
            r = &mut run => return match r {
                _ if again => End::Again,
                Ok(Ok(())) => End::Failed(t("已停止", "Stopped").into()),
                Ok(Err(e)) => End::Failed(format!("{e:#}")),
                Err(_) => End::Failed(t("程序内部错误", "Internal error").into()),
            },
            o = orders.recv() => match o {
                None | Some(Order::Quit) => break End::Quit,
                Some(Order::Changed { now }) => {
                    (again, at_once) = (true, at_once | now);
                    if !at_once && app.busy() {
                        app.pending.store(true, Ordering::Release);
                        settings_window::refresh_speech();
                    }
                    tick.reset();
                }
                Some(Order::Wish(w)) => app.wish(w),
            },
            _ = tick.tick(), if again && (at_once || !app.busy()) => break End::Again,
        }
    };
    // before it is up there is nothing yet that has to be let go
    if app.running() {
        app.send(Ev::Leave);
        let _ = tokio::time::timeout(LETS_GO, &mut run).await;
    }
    end
}

/// Whether the file has been changed by somebody else, and they are done with it: it is the same twice in a row.
fn rewritten(known: &mut String, last: &mut String, now: String) -> bool {
    let done = now == *last && now != *known;
    if done {
        known.clone_from(&now);
    }
    *last = now;
    done
}

/// Merge only changed fields with the current file under the same lock as
/// account edits. The UI and a mouse drag can complete in either order.
fn edited(source: &str, edit: impl FnOnce(BallOptions) -> Result<BallOptions>) -> Result<(BallOptions, String)> {
    let options = edit(toml::from_str::<Config>(source).map_err(|_| anyhow::anyhow!("settings.toml"))?.ball)?;
    let next = options.updated(source).map_err(anyhow::Error::msg)?;
    Ok((options, next))
}

fn replace_settings(path: &std::path::Path, source: &str, next: &str) -> Result<()> {
    use std::io::Write;
    let temp = path.with_extension(format!("ball-{}.tmp", std::process::id()));
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&temp)?;
    let result = (|| -> Result<()> {
        file.write_all(format!("\u{feff}{}", next.replace('\n', "\r\n")).as_bytes())?;
        file.sync_all()?;
        drop(file);
        anyhow::ensure!(read_text(path)? == source, "{}", t("设置已更改，请重试", "Settings changed, try again"));
        std::fs::rename(&temp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(temp);
    }
    result
}

/// Allow hand edits to [ball] to take effect without restarting active work.
fn appearance_only(was: &str, now: &str) -> Option<BallOptions> {
    let rest = |s: &str| {
        let mut t = toml::from_str::<toml::Table>(s).ok()?;
        t.remove("ball");
        Some(t)
    };
    if rest(was)? != rest(now)? {
        return None;
    }
    let options = toml::from_str::<Config>(now).ok()?.ball;
    options.check().ok()?;
    Some(options)
}

/// Whatever is written into the settings file counts without a restart.
async fn reread(app: Arc<App>) {
    let (file, mut last, mut tick) = (Home(app.folder.clone()).settings(), String::new(), tokio::time::interval(REREAD));
    loop {
        tick.tick().await;
        let writer = accounts::SETTINGS_WRITE.lock().unwrap();
        let mut known = app.read.lock().unwrap();
        let Ok(now) = read_text(&file) else { continue };
        if now == last
            && now != *known
            && let Some(options) = appearance_only(&known, &now)
        {
            *known = now;
            drop(known);
            app.configure_ball(options);
        } else if rewritten(&mut known, &mut last, now) {
            drop(known);
            drop(writer);
            app.changed(false);
        }
    }
}

async fn engine(app: Arc<App>, mut orders: UnboundedReceiver<Order>) {
    if !app.accounts().ready() {
        // nothing is connected yet
        app.guiding.store(true, Ordering::Relaxed);
    }
    if app.guiding() {
        app.settings("");
    }
    loop {
        let (mut trouble, mut page) = (None, "");
        if app.guiding() {
            app.ball.engine(Engine::Off);
        } else if app.accounts().ready() {
            app.ball.engine(Engine::Starting);
            let end = work(&app, &mut orders).await;
            app.down();
            match end {
                End::Quit => return,
                End::Again => continue,
                End::Failed(why) => {
                    let known = Trouble::of(&why, app.accounts().api());
                    trouble = Some(known.and_then(Trouble::cure).unwrap_or(Cure::Again));
                    page = known.map_or("", |k| app.accounts().page_about(k));
                    app.ball.engine(match known {
                        // what is wrong with it the user cannot know otherwise
                        Some(k) => Engine::Trouble { text: k.text(), button: k.button().into(), why: if k == Trouble::Unfit { why.replace(crate::trouble::OWN, "") } else { String::new() } },
                        None => Engine::Trouble { text: t("未能启动", "Couldn’t start").into(), button: t("重试", "Try again").into(), why },
                    });
                }
            }
        } else {
            trouble = Some(Cure::Settings);
            app.ball.engine(Engine::Trouble { text: t("未连接账号", "No account").into(), button: t("连接", "Connect").into(), why: String::new() });
        }
        loop {
            match orders.recv().await {
                None | Some(Order::Quit) => return,
                Some(Order::Changed { .. }) => break,
                Some(Order::Wish(Wish::Press(Press::Mend))) => match trouble {
                    Some(Cure::Again) => break,
                    Some(Cure::Settings) => app.settings(page),
                    Some(Cure::Web(what)) => settings_window::show(what),
                    None => {}
                },
                Some(Order::Wish(Wish::Press(Press::Menu))) => app.menu(),
                Some(Order::Wish(w @ Wish::Moved { .. })) => app.wish(w),
                Some(Order::Wish(_)) => {}
            }
        }
    }
}

/// The whole program, until the user leaves it. `guide`: with the first steps, even if they have been done before.
pub fn start(guide: bool, local_speech: Option<String>) -> Result<()> {
    // the handle is never closed, so the name is taken as long as we are there
    let only = unsafe { CreateMutexW(None, false, w!("Local\\SayHand")) }.context("CreateMutexW");
    if only.is_ok() && unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        if let Some(h) = tray::other() {
            tray::wake(h);
        }
        return Ok(());
    }
    let home = Home::of_the_program()?;
    home.prepare()?;
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    let (orders, orders_rx) = unbounded_channel();
    let (buttons, wishes) = (StopButton::default(), orders.clone());
    let ball = Ball::start(buttons.clone(), move |w| drop(wishes.send(Order::Wish(w))))?;
    let options = Config::load(&home.settings(), None, None).map(|cfg| cfg.ball).unwrap_or_default();
    let app = Arc::new(App {
        local_speech,
        pending: AtomicBool::new(false),
        appearance: Mutex::new(options.clone()),
        status: status::File::new(home.0.clone()),
        ball,
        buttons,
        folder: home.0,
        orders,
        work: Mutex::default(),
        face: Mutex::default(),
        fresh: AtomicBool::new(false),
        read: Mutex::default(),
        guiding: AtomicBool::new(guide),
        hidden: AtomicBool::new(false),
        off: Switch::default(),
        heard: Mutex::new(Heard::Typing),
        tray: AtomicIsize::new(0),
        runtime: runtime.handle().clone(),
    });
    app.configure_ball(options);
    app.accounts().apply_proxy();
    app.speak();
    *app.read.lock().unwrap() = read_text(&app.accounts().0.settings()).unwrap_or_default();
    runtime.spawn(reread(app.clone()));
    let ears = Arc::downgrade(&app);
    ui::set_front(move |f| {
        if let Some(app) = ears.upgrade() {
            app.told(f);
        }
    });
    let (working, handle) = (app.clone(), runtime.handle().clone());
    let engine = std::thread::spawn(move || {
        handle.block_on(engine(working.clone(), orders_rx));
        // also when it was Windows that wanted us to go
        match working.tray.load(Ordering::Relaxed) {
            0 => {}
            h => tray::leave(h),
        }
    });
    let end = tray::serve(app.clone());
    settings_window::close();
    app.quit();
    let _ = engine.join();
    app.ball.quit();
    app.status.close();
    runtime.shutdown_timeout(Duration::from_secs(1));
    end
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_user_has_switched_off_is_still_off_when_the_work_begins_anew() {
        let begins = |s: &Switch| s.args().contains(&"--start".to_string());
        let (on, off) = (Face { live: true, open: true, ..Default::default() }, Face { live: true, off: true, ..Default::default() });
        let s = Switch::default();
        assert!(begins(&s), "at first it listens");
        s.told(&Face::default(), &on);
        assert!(begins(&s));
        // the button at the top; and the work is gone before it can say anything
        s.turn(true);
        assert!(!begins(&s));
        s.told(&on, &Face { hears: true, ..on.clone() });
        assert!(!begins(&s), "that was before the press");
        // it begins anew: nothing is known about it, and then it says the same
        s.told(&Face::default(), &off);
        assert!(!begins(&s));
        // the user wants it again: with the button, or in a way that only the work knows of
        s.turn(false);
        assert!(begins(&s));
        s.told(&on, &off);
        assert!(!begins(&s), "the hotkey, or nobody was there for long");
        s.told(&off, &on);
        assert!(begins(&s));
        // a connection that is lost, or a key that is wrong, is no wish of the user's
        let lost = Face { open: false, lost: true, ..on.clone() };
        assert!(on.listens() && lost.listens() && !off.listens(), "whoever stops it while it waits does not want it to come back by itself");
        assert!(!Face { live: false, ..on.clone() }.listens() && !Face { live: false, ..lost.clone() }.listens());
        s.told(&on, &lost);
        s.told(&on, &Face { open: false, ..on.clone() });
        assert!(begins(&s));
    }

    #[test]
    fn moving_and_saving_a_style_do_not_undo_each_other_or_restart_work() {
        let base = "[model]\nquick = false\n[ball]\nstatus_file = true\n";
        let change = |b| Ok(BallOptions { scale: 0.75, ..b });
        let drag = |b| Ok(BallOptions { display: "left".into(), offset_x: 42, ..b });
        let (_, a) = edited(base, change).unwrap();
        let (_, b) = edited(base, drag).unwrap();
        for (prefs, text) in [edited(&a, drag).unwrap(), edited(&b, change).unwrap()] {
            assert!(prefs.status_file && prefs.offset_x == 42 && prefs.display == "left" && prefs.scale == 0.75);
            assert_eq!(appearance_only(base, &text), Some(prefs));
            assert!(appearance_only(base, &text.replace("quick = false", "quick = true")).is_none());
        }
    }

    #[test]
    fn a_newer_external_edit_is_not_overwritten_by_a_late_drag() {
        let dir = std::env::temp_dir().join(format!("sayhand-ball-edit-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join("settings.toml");
        let first = "[ball]\noffset_y = 12\n";
        let newer = "[ball]\noffset_y = 50\n";
        crate::prompts::write_text(&file, newer).unwrap();
        assert!(replace_settings(&file, first, "[ball]\noffset_y = 3\n").is_err());
        assert_eq!(read_text(&file).unwrap(), newer);
        replace_settings(&file, newer, first).unwrap();
        assert_eq!(read_text(&file).unwrap(), first);
        std::fs::remove_file(file).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn the_settings_file_counts_once_somebody_is_done_with_it() {
        let (mut known, mut last) = ("a".to_string(), String::new());
        let mut see = |now: &str| rewritten(&mut known, &mut last, now.into());
        assert_eq!(["a", "a", "ab", "abc", "abc", "abc", "a", "a"].map(&mut see), [false, false, false, false, true, false, false, true]);
    }
}
