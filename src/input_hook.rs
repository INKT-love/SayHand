//! Watches the real mouse and keyboard. Moving the mouse is always free, because we have a pointer of our own.
//! A real click, a turn of the wheel or a key press means the user takes over: the executor stops before the next event.
use crate::annotate::Watch;
use crate::chord::Chord;
use crate::keys::{ALT, CTRL, Combo, Hold, ESC, MOUSE4, MOUSE5, RIGHT_ALT, SHIFT, modifier};
use crate::pointer_lease::{Lease, Verdict};
use crate::overlay::{Press, StopButton};
use anyhow::{Result, anyhow};
use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Windows repeats a key that is held at least this often, whatever the user has set.
pub const REPEATS: Duration = Duration::from_millis(1500);

/// Volume and media keys.
const VOLUME: std::ops::RangeInclusive<u16> = 0xAD..=0xB7;

/// Which kind of input took over. Never which key: that is nobody's business.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Touch {
    Key,
    Button,
    Wheel,
}

impl std::fmt::Display for Touch {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(match self {
            Self::Key => "键盘输入",
            Self::Button => "鼠标点击",
            Self::Wheel => "滚轮",
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum GuardEv {
    /// Where the mouse was with it; None for a key, and for a click that was held back and so reached no program.
    Takeover(Touch, Option<(i32, i32)>),
    Stop,
    Toggle,
    Confirm,
    /// The key to talk with was pressed, or let go.
    Talk(bool),
    /// It was not to talk: more keys followed, and it is a shortcut for the program in front.
    NoTalk,
    /// The key of the session hotkey with the wrong modifiers: which are missing, which are too many.
    Miss { missing: u8, extra: u8 },
    /// The button that closes the text with this id was pressed. No takeover: the click never reaches another program.
    Close(String),
    /// The stop button beside our pointer was pressed. No takeover either.
    Halt,
    /// No to a question.
    Refuse,
    /// The session is wanted, or not wanted any more, whether or not there is one.
    Session(bool),
    /// Something at the top of the screen was pressed that is no business of the work.
    Front(Press),
    /// A real left-button drag of the ball. These are only for the application, never the agent.
    BallDrag {
        start: (i32, i32),
        at: (i32, i32),
        done: bool,
    },
    /// Try once more what has failed.
    Again,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mouse {
    /// How far this event wants to move the pointer.
    Move(i32, i32),
    /// Button number, pressed or released.
    Button(u8, bool),
    Wheel,
}

struct BallDrag {
    start: (i32, i32),
    at: (i32, i32),
    moved: bool,
}

/// Thread exit, hook removal and unwinding must not leave the executor waiting.
struct BallBarrier(Arc<Lease>);

impl Drop for BallBarrier {
    fn drop(&mut self) {
        self.0.ball_press(false);
    }
}

/// Pure decision logic, so it can be tested without hooks.
pub struct Core {
    toggle: Combo,
    confirm: Combo,
    lease: Arc<Lease>,
    marks: Watch,
    stop: StopButton,
    last_esc: Option<Instant>,
    swallowed: Option<u16>,
    /// The key that is held to talk, if there is one; and when it was last heard of while it is down.
    talk: Option<u16>,
    talking: Option<Instant>,
    /// Or modifiers that are held together.
    chord: Option<Chord>,
    /// Modifiers the executor has pressed and not let go yet.
    ours: u8,
    /// Buttons whose press was hidden, so the release has to be hidden too.
    hidden: u8,
    /// This press is on a menu that belongs to what the user types for us.
    on_our_menu: bool,
    ball_drag: Option<BallDrag>,
    drag_size: (i32, i32),
    _ball_barrier: BallBarrier,
}

impl Core {
    pub fn new(toggle: Combo, confirm: Combo, lease: Arc<Lease>, marks: Watch, stop: StopButton) -> Self {
        Self {
            toggle,
            confirm,
            _ball_barrier: BallBarrier(lease.clone()),
            lease,
            marks,
            stop,
            last_esc: None,
            swallowed: None,
            talk: None,
            talking: None,
            chord: None,
            ours: 0,
            hidden: 0,
            on_our_menu: false,
            ball_drag: None,
            drag_size: (4, 4),
        }
    }

    /// The user holds this to talk, see `keys::to_hold`.
    pub fn talking_with(self, talk: Option<Hold>) -> Self {
        match talk {
            Some(Hold::Mods(m)) => Self { talk: None, chord: Some(Chord::new(m)), ..self },
            Some(Hold::Key(k)) => Self { talk: Some(k), chord: None, ..self },
            None => Self { talk: None, chord: None, ..self },
        }
    }

    /// Where the right Alt is AltGr, Windows says before it that the left Ctrl went down or up as well. Without its Alt that must not be seen.
    fn half_of_altgr(&self, vk: u16, scan: u32) -> bool {
        self.talk == Some(RIGHT_ALT) && vk == 0xA2 && scan == 0x21D
    }

    /// One key event from Windows: what is to be said about it, whether other programs hear of it, and what they are told instead.
    pub fn press(&mut self, (vk, scan): (u16, u32), down: bool, injected: bool, held: u8, now: Instant) -> (Vec<GuardEv>, bool, Vec<(u16, bool)>) {
        let canceled = if down && !injected { self.cancel_ball_drag() } else { None };
        if !injected && self.half_of_altgr(vk, scan) {
            return (canceled.into_iter().collect(), true, vec![]);
        }
        // Esc and the volume mean the same whatever is held to talk
        let alone = vk == ESC || VOLUME.contains(&vk);
        let (mut step, mut held) = (crate::chord::Step::default(), held);
        if !injected && let Some(c) = &mut self.chord {
            if modifier(vk) != 0 {
                let mut s = c.modifier(vk, scan, down, held, now);
                if let Some(ev) = canceled {
                    s.evs.insert(0, ev);
                }
                return (s.evs, s.hide, s.tell);
            }
            if down && !alone {
                step = c.other(vk, now);
                if !step.tell.is_empty() {
                    held |= c.known();
                }
            }
        }
        let (ev, hide) = self.key(vk, down, injected, held, now);
        // one of our own hotkeys: the others learn only of its modifiers
        if hide {
            step.tell.pop();
        }
        if let Some(ev) = canceled {
            step.evs.insert(0, ev);
        }
        step.evs.extend(ev);
        (step.evs, hide || step.hide, step.tell)
    }

    /// Returns (event, hide this key from other programs).
    /// `held` are the modifiers Windows says are down. Counting them here would go wrong for good after one missed release.
    pub fn key(&mut self, vk: u16, down: bool, injected: bool, held: u8, now: Instant) -> (Option<GuardEv>, bool) {
        if injected {
            self.ours = if down { self.ours | modifier(vk) } else { self.ours & !modifier(vk) };
        }
        // a modifier alone may be the start of one of our own hotkeys
        if injected || modifier(vk) != 0 && self.talk != Some(vk) {
            return (None, false);
        }
        // one whose release nobody saw
        self.ours &= held;
        if self.talk == Some(vk) {
            if !down && self.talking.take().is_some() {
                return (Some(GuardEv::Talk(false)), true);
            }
            // together with another key it is for the program in front, unless that key is one we hold down ourselves: the user talks while
            // the executor is at work, and these may just be pressing a shortcut
            if down && (self.talking.is_some() || held & !self.ours == 0 || self.lease.keys_held()) {
                // while it is down it repeats many times a second. After a longer silence it is pressed again, and nobody saw it go up:
                // that happens on the lock screen, for one
                let repeat = self.talking.replace(now).is_some_and(|t| now - t < REPEATS);
                return ((!repeat).then_some(GuardEv::Talk(true)), true);
            }
        }
        if !down {
            let hide = self.swallowed == Some(vk);
            if hide {
                self.swallowed = None;
            }
            return (None, hide);
        }
        for (c, ev) in [(&self.toggle, GuardEv::Toggle), (&self.confirm, GuardEv::Confirm)] {
            if c.mods == held && c.main() == Some(vk) {
                let repeat = self.swallowed == Some(vk);
                self.swallowed = Some(vk);
                return ((!repeat).then_some(ev), true);
            }
        }
        // our own hotkey still held down while its modifiers were already let go
        if self.swallowed == Some(vk) {
            return (None, true);
        }
        // the plain key belongs to other programs, but with some of the modifiers it was meant for us
        if self.toggle.main() == Some(vk) && held & self.toggle.mods != 0 {
            return (Some(GuardEv::Miss { missing: self.toggle.mods & !held, extra: held & !self.toggle.mods }), false);
        }
        // together with the keys we hold down it would be a shortcut nobody meant
        let hide = self.lease.keys_held();
        if hide {
            self.swallowed = Some(vk);
        }
        if vk == ESC {
            let twice = self.last_esc.is_some_and(|t| now - t <= Duration::from_secs(1));
            self.last_esc = (!twice).then_some(now);
            return (twice.then_some(GuardEv::Stop), hide);
        }
        // volume and media keys have nothing to do with the screen
        if VOLUME.contains(&vk) {
            return (None, hide);
        }
        // what is typed for us is no takeover
        if crate::type_box::is_open() {
            return (None, hide);
        }
        self.lease.touched(true, now);
        (Some(GuardEv::Takeover(Touch::Key, None)), hide)
    }

    /// What a press on the mouse means for the keys that are held: `mouse` says what it means for everything else.
    fn clicked(&mut self, m: Mouse, injected: bool, now: Instant) -> Vec<GuardEv> {
        let canceled = if !injected && matches!(m, Mouse::Button(_, true) | Mouse::Wheel) { self.cancel_ball_drag() } else { None };
        let mut events = match &mut self.chord {
            Some(c) if !injected && matches!(m, Mouse::Button(_, true) | Mouse::Wheel) => c.clicked(now),
            _ => vec![],
        };
        if let Some(ev) = canceled {
            events.insert(0, ev);
        }
        events
    }

    /// A different gesture abandons typing, but the hidden left-button release still belongs to us.
    fn cancel_ball_drag(&mut self) -> Option<GuardEv> {
        let drag = self.ball_drag.take()?;
        let hand = self.lease.home().unwrap_or(drag.at);
        self.marks.mouse_at(hand.0, hand.1);
        drag.moved.then_some(GuardEv::BallDrag { start: drag.start, at: drag.start, done: true })
    }

    /// Called after the sink has seen every event from this real input. A
    /// short click bumps generation before the executor's barrier is lifted.
    fn dispatched(&self) {
        if self.ball_drag.is_none() && self.lease.ball_pressed() {
            self.lease.ball_press(false);
        }
    }

    fn crossed_drag_size(&self, start: (i32, i32), at: (i32, i32)) -> bool {
        (i64::from(at.0) - i64::from(start.0)).abs() >= i64::from(self.drag_size.0.max(1)) || (i64::from(at.1) - i64::from(start.1)).abs() >= i64::from(self.drag_size.1.max(1))
    }

    /// `at`: where the pointer is with this event.
    pub fn mouse(&mut self, m: Mouse, at: (i32, i32), injected: bool, now: Instant) -> (Option<GuardEv>, Verdict) {
        if injected {
            return (None, Verdict::default());
        }
        if let Mouse::Button(b @ 3.., down) = m && self.talk == Some(if b == 3 { MOUSE4 } else { MOUSE5 }) {
            // whatever is held along with it, nobody else hears of this button
            let was = if down { self.talking.replace(now) } else { self.talking.take() };
            return ((down || was.is_some()).then_some(GuardEv::Talk(down)), Verdict { hide: down || was.is_some(), warp: None });
        }
        match m {
            Mouse::Move(dx, dy) => {
                let v = self.lease.on_move((dx, dy), now);
                // The OS pointer may be at an executor's target. on_move first updates the user's hand.
                let hand = v.warp.or_else(|| self.lease.home()).unwrap_or(at);
                if let Some(mut drag) = self.ball_drag.take() {
                    self.marks.mouse_at(hand.0, hand.1);
                    if self.stop.bounds().is_none() {
                        let ev = drag.moved.then_some(GuardEv::BallDrag { start: drag.start, at: drag.start, done: true });
                        return (ev, v);
                    }
                    let changed = hand != drag.at;
                    drag.at = hand;
                    drag.moved |= self.crossed_drag_size(drag.start, hand);
                    let ev = (drag.moved && changed).then_some(GuardEv::BallDrag { start: drag.start, at: hand, done: false });
                    self.ball_drag = Some(drag);
                    return (ev, v);
                }
                // while the pointer is on loan it is not where the user's mouse is
                if !v.hide {
                    self.marks.mouse_at(at.0, at.1);
                }
                (None, v)
            }
            Mouse::Button(b, false) => {
                if b == 0
                    && let Some(mut drag) = self.ball_drag.take()
                {
                    self.hidden &= !1;
                    // Releasing does not move the hand. The executor may just have returned a
                    // loan while its SetCursorPos has not reached the hook yet.
                    let hand = self.lease.home().unwrap_or(drag.at);
                    self.marks.mouse_at(hand.0, hand.1);
                    drag.moved |= self.crossed_drag_size(drag.start, hand);
                    let ev = if drag.moved {
                        Some(GuardEv::BallDrag { start: drag.start, at: hand, done: true })
                    } else {
                        (self.stop.at(hand.0, hand.1) == Some(Press::Ball)).then_some(GuardEv::Front(Press::Ball))
                    };
                    return (ev, Verdict { hide: true, warp: None });
                }
                let hide = self.hidden & (1 << b) != 0;
                self.hidden &= !(1 << b);
                if !hide {
                    // whoever has dragged something is done only now
                    self.lease.touched(false, now);
                }
                (None, Verdict { hide, warp: None })
            }
            Mouse::Button(b, true) => {
                if b == 0 && self.hidden & 1 != 0 {
                    return (None, Verdict { hide: true, warp: None });
                }
                // such as paste. It may lie on our buttons, and what is typed for us is no takeover
                if self.on_our_menu {
                    return (None, Verdict::default());
                }
                // while the pointer is on loan the user's mouse is where it was borrowed
                let hand = self.lease.home().unwrap_or(at);
                if b <= 1 && let Some(p) = self.stop.at(hand.0, hand.1) {
                    if p == Press::Field {
                        return (None, Verdict::default());
                    }
                    self.hidden |= 1 << b;
                    if b == 0 && p == Press::Ball {
                        self.lease.ball_press(true);
                        self.marks.mouse_at(hand.0, hand.1);
                        self.ball_drag = Some(BallDrag { start: hand, at: hand, moved: false });
                        return (None, Verdict { hide: true, warp: None });
                    }
                    let ev = match p {
                        _ if b == 1 => GuardEv::Front(Press::Menu),
                        Press::Stop => GuardEv::Halt,
                        Press::Yes => GuardEv::Confirm,
                        Press::No => GuardEv::Refuse,
                        p => GuardEv::Front(p),
                    };
                    return (Some(ev), Verdict { hide: true, warp: None });
                }
                if b == 0 && self.lease.home().is_none()
                    && let Some(id) = self.marks.button_at(at.0, at.1)
                {
                    self.hidden |= 1;
                    return (Some(GuardEv::Close(id)), Verdict { hide: true, warp: None });
                }
                let mut v = self.lease.on_press(now);
                v.hide |= self.lease.keys_held();
                self.hidden |= (v.hide as u8) << b;
                (Some(GuardEv::Takeover(Touch::Button, (!v.hide).then_some(at))), v)
            }
            Mouse::Wheel => {
                let mut v = self.lease.on_press(now);
                v.hide |= self.lease.keys_held();
                (Some(GuardEv::Takeover(Touch::Wheel, (!v.hide).then_some(at))), v)
            }
        }
    }
}

fn held() -> u8 {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    [CTRL, ALT, SHIFT, 0x5B, 0x5C].into_iter().filter(|&k| unsafe { GetAsyncKeyState(k as i32) } < 0).fold(0, |m, k| m | modifier(k))
}

type Sink = Box<dyn Fn(GuardEv)>;

thread_local! {
    static STATE: RefCell<Option<(Core, Sink)>> = const { RefCell::new(None) };
}

unsafe extern "system" fn key_proc(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let k = unsafe { &*(l.0 as *const KBDLLHOOKSTRUCT) };
        let injected = k.flags.0 & (LLKHF_INJECTED.0 | LLKHF_LOWER_IL_INJECTED.0) != 0;
        let down = matches!(w.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        // what we say in the user's name was dealt with when they pressed it
        let ours = injected && k.dwExtraInfo == crate::input::USERS;
        let (hide, tell) = STATE.with_borrow_mut(|s| {
            let (Some((core, sink)), false) = (s, ours) else { return (false, vec![]) };
            let (evs, hide, tell) = core.press((k.vkCode as u16, k.scanCode), down, injected, held(), Instant::now());
            evs.into_iter().for_each(sink);
            core.dispatched();
            (hide, tell)
        });
        // outside the borrow above: this calls the hook again
        if !tell.is_empty() {
            crate::input::tell(&tell);
        }
        if hide {
            return LRESULT(1);
        }
    }
    unsafe { CallNextHookEx(None, code, w, l) }
}

/// The number of the button at the side: the back one comes first.
fn side(m: &MSLLHOOKSTRUCT) -> u8 {
    if m.mouseData >> 16 == 2 { 4 } else { 3 }
}

unsafe extern "system" fn mouse_proc(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let m = unsafe { &*(l.0 as *const MSLLHOOKSTRUCT) };
        let injected = m.flags & (LLMHF_INJECTED | LLMHF_LOWER_IL_INJECTED) != 0;
        let ev = match w.0 as u32 {
            WM_MOUSEMOVE => {
                let mut p = Default::default();
                let _ = unsafe { GetCursorPos(&mut p) };
                Some(Mouse::Move(m.pt.x - p.x, m.pt.y - p.y))
            }
            WM_LBUTTONDOWN => Some(Mouse::Button(0, true)),
            WM_LBUTTONUP => Some(Mouse::Button(0, false)),
            WM_RBUTTONDOWN => Some(Mouse::Button(1, true)),
            WM_RBUTTONUP => Some(Mouse::Button(1, false)),
            WM_MBUTTONDOWN => Some(Mouse::Button(2, true)),
            WM_MBUTTONUP => Some(Mouse::Button(2, false)),
            WM_XBUTTONDOWN => Some(Mouse::Button(side(m), true)),
            WM_XBUTTONUP => Some(Mouse::Button(side(m), false)),
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => Some(Mouse::Wheel),
            _ => None,
        };
        let v = STATE.with_borrow_mut(|s| {
            let (Some((core, sink)), Some(ev)) = (s, ev) else { return Verdict::default() };
            let now = Instant::now();
            // whoever opens a menu anywhere else leaves the line they type in, and that closes it
            core.on_our_menu = matches!(ev, Mouse::Button(0 | 1, true)) && crate::type_box::is_open() && crate::type_box::menu_at(m.pt.x, m.pt.y);
            core.clicked(ev, injected, now).into_iter().for_each(&mut *sink);
            let (g, v) = core.mouse(ev, (m.pt.x, m.pt.y), injected, now);
            if let Some(g) = g {
                sink(g);
            }
            core.dispatched();
            v
        });
        // outside the borrow above: moving the pointer may call this hook again
        if let Some((x, y)) = v.warp {
            let _ = unsafe { SetCursorPos(x, y) };
        }
        if v.hide {
            return LRESULT(1);
        }
    }
    unsafe { CallNextHookEx(None, code, w, l) }
}

/// The hooks are there as long as this is.
pub struct Hooks(u32);

impl Drop for Hooks {
    fn drop(&mut self) {
        let _ = unsafe { PostThreadMessageW(self.0, WM_QUIT, WPARAM(0), LPARAM(0)) };
    }
}

/// Install the hooks on a dedicated thread. `generation` is bumped right inside the hook, so the executor stops without
/// waiting for any other thread.
pub fn start(mut core: Core, generation: Arc<AtomicU64>, on: impl Fn(GuardEv) + Send + 'static) -> Result<Hooks> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || unsafe {
        core.drag_size = (GetSystemMetrics(SM_CXDRAG).max(1), GetSystemMetrics(SM_CYDRAG).max(1));
        let sink = move |ev| {
            if interrupts(&ev) {
                generation.fetch_add(1, Ordering::Relaxed);
            }
            on(ev)
        };
        STATE.set(Some((core, Box::new(sink))));
        let module = GetModuleHandleW(None).ok().map(|m| m.into());
        let hooks = SetWindowsHookExW(WH_KEYBOARD_LL, Some(key_proc), module, 0)
            .and_then(|k| Ok((k, SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), module, 0)?)));
        let up = hooks.as_ref().ok().copied();
        let _ = tx.send(hooks.map(|_| Hooks(GetCurrentThreadId())).map_err(|e| anyhow!("无法安装键鼠钩子：{e}")));
        let Some((keys, mouse)) = up else { return };
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {}
        let _ = (UnhookWindowsHookEx(keys), UnhookWindowsHookEx(mouse));
    });
    rx.recv()?
}

fn interrupts(ev: &GuardEv) -> bool {
    matches!(ev, GuardEv::Takeover(..) | GuardEv::Stop | GuardEv::Halt | GuardEv::Front(Press::Ball))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::vk;

    /// A core with a keyboard: knows which modifiers are really down.
    struct Desk {
        c: Core,
        held: u8,
    }

    impl Desk {
        fn key(&mut self, vk: u16, down: bool, injected: bool, now: Instant) -> (Option<GuardEv>, bool) {
            let r = self.c.key(vk, down, injected, self.held, now);
            // what is hidden never gets as far as the state of the keyboard
            if down && !r.1 { self.held |= modifier(vk) } else { self.held &= !modifier(vk) }
            r
        }
        fn mouse(&mut self, m: Mouse, injected: bool, now: Instant) -> (Option<GuardEv>, Verdict) {
            self.c.mouse(m, (0, 0), injected, now)
        }
    }

    fn with_marks(marks: Watch) -> Desk {
        with(marks, StopButton::default())
    }

    fn with(marks: Watch, stop: StopButton) -> Desk {
        let c = Core::new(Combo::parse("ctrl+alt+shift+f9").unwrap(), Combo::parse("ctrl+alt+shift+enter").unwrap(), Arc::default(), marks, stop);
        Desk { c, held: 0 }
    }

    fn core() -> Desk {
        with_marks(Watch::default())
    }

    fn ball() -> (Core, StopButton) {
        let stop = StopButton::default();
        stop.set_all(vec![(Press::Stop, [180, 100, 200, 140]), (Press::Yes, [200, 100, 220, 140]), (Press::No, [220, 100, 240, 140]), (Press::Ball, [100, 100, 240, 140])]);
        let mut c = with(Watch::default(), stop.clone()).c;
        c.drag_size = (4, 6);
        (c, stop)
    }

    /// Match the hook's full mouse route, including chord/cancellation events.
    fn real_mouse(c: &mut Core, m: Mouse, at: (i32, i32), now: Instant) -> (Vec<GuardEv>, Verdict) {
        let mut events = c.clicked(m, false, now);
        let (event, verdict) = c.mouse(m, at, false, now);
        events.extend(event);
        c.dispatched();
        (events, verdict)
    }

    #[test]
    fn ball_barrier_is_immediate_but_a_short_click_dispatches_before_it_is_released() {
        let (mut c, _) = ball();
        let now = Instant::now();
        real_mouse(&mut c, Mouse::Button(0, true), (110, 110), now);
        assert!(c.lease.ball_pressed());
        let (event, _) = c.mouse(Mouse::Button(0, false), (110, 110), false, now);
        assert_eq!(event, Some(GuardEv::Front(Press::Ball)));
        assert!(c.lease.ball_pressed(), "the native sink must bump generation first");
        c.dispatched();
        assert!(!c.lease.ball_pressed());
    }

    #[test]
    fn annotation_hover_is_current_without_another_move_after_a_ball_drag() {
        let (mut c, _) = ball();
        let now = Instant::now();
        real_mouse(&mut c, Mouse::Button(0, true), (110, 110), now);
        real_mouse(&mut c, Mouse::Move(200, 150), (310, 260), now);
        real_mouse(&mut c, Mouse::Button(0, false), (310, 260), now);
        assert_eq!(c.marks.mouse().0, (310., 260.));
        assert!(!c.lease.ball_pressed());
    }

    #[test]
    fn a_drag_and_its_cancellation_sync_annotation_hover_to_the_real_hand() {
        for cancel in [false, true] {
            let (mut c, _) = ball();
            let now = Instant::now();
            c.lease.begin(|| (110, 110), Duration::from_secs(5));
            real_mouse(&mut c, Mouse::Button(0, true), (700, 700), now);
            real_mouse(&mut c, Mouse::Move(30, 10), (730, 710), now);
            assert_eq!(c.marks.mouse().0, (140., 120.));
            if cancel {
                let _ = c.press((ESC, 0), true, false, 0, now);
                c.dispatched();
            } else {
                real_mouse(&mut c, Mouse::Button(0, false), (700, 700), now);
            }
            assert_eq!(c.marks.mouse().0, (140., 120.));
            assert!(!c.lease.ball_pressed());
        }
    }

    #[test]
    fn injected_events_keep_the_ball_barrier_and_dropping_the_hook_core_releases_it() {
        let (mut c, _) = ball();
        let lease = c.lease.clone();
        let now = Instant::now();
        real_mouse(&mut c, Mouse::Button(0, true), (110, 110), now);
        for input in [Mouse::Button(0, false), Mouse::Move(20, 0)] {
            c.mouse(input, (130, 110), true, now);
            c.dispatched();
            assert!(lease.ball_pressed());
        }
        drop(c);
        assert!(!lease.ball_pressed());
    }

    #[test]
    fn a_ball_click_waits_for_release_and_does_not_take_over_while_down() {
        let (mut c, _) = ball();
        let now = Instant::now();
        let hidden = Verdict { hide: true, warp: None };
        assert_eq!(real_mouse(&mut c, Mouse::Button(0, true), (110, 110), now), (vec![], hidden));
        assert_eq!(real_mouse(&mut c, Mouse::Move(3, 5), (113, 115), now), (vec![], Verdict::default()));
        assert_eq!(real_mouse(&mut c, Mouse::Button(0, false), (113, 115), now), (vec![GuardEv::Front(Press::Ball)], Verdict { hide: true, warp: None }));
        assert!(!c.lease.just_used(Duration::from_secs(1), Duration::from_secs(1)));
        assert!(c.ball_drag.is_none());
    }

    #[test]
    fn crossing_either_drag_threshold_moves_the_ball_and_never_types() {
        for movement in [(4, 0), (0, 6), (-4, 0), (0, -6)] {
            let (mut c, _) = ball();
            let now = Instant::now();
            let start = (110, 110);
            real_mouse(&mut c, Mouse::Button(0, true), start, now);
            let at = (start.0 + movement.0, start.1 + movement.1);
            assert_eq!(real_mouse(&mut c, Mouse::Move(movement.0, movement.1), at, now).0, vec![GuardEv::BallDrag { start, at, done: false }]);
            assert_eq!(real_mouse(&mut c, Mouse::Button(0, false), at, now), (vec![GuardEv::BallDrag { start, at, done: true }], Verdict { hide: true, warp: None }));
            assert!(c.ball_drag.is_none());
            assert_eq!(real_mouse(&mut c, Mouse::Button(0, false), at, now), (vec![], Verdict::default()));
        }
    }

    #[test]
    fn dragging_across_buttons_or_back_to_the_start_does_not_activate_them() {
        let (mut c, _) = ball();
        let now = Instant::now();
        let start = (110, 110);
        real_mouse(&mut c, Mouse::Button(0, true), start, now);
        assert_eq!(real_mouse(&mut c, Mouse::Move(80, 0), (190, 110), now).0, vec![GuardEv::BallDrag { start, at: (190, 110), done: false }]);
        assert_eq!(real_mouse(&mut c, Mouse::Move(-80, 0), start, now).0, vec![GuardEv::BallDrag { start, at: start, done: false }]);
        assert_eq!(real_mouse(&mut c, Mouse::Button(0, false), start, now).0, vec![GuardEv::BallDrag { start, at: start, done: true }]);
    }

    #[test]
    fn safety_buttons_right_click_and_the_input_field_keep_their_immediate_behavior() {
        let (mut c, stop) = ball();
        let now = Instant::now();
        for (button, at, event) in [(0, (190, 110), GuardEv::Halt), (0, (210, 110), GuardEv::Confirm), (0, (230, 110), GuardEv::Refuse), (1, (110, 110), GuardEv::Front(Press::Menu))] {
            assert_eq!(real_mouse(&mut c, Mouse::Button(button, true), at, now), (vec![event], Verdict { hide: true, warp: None }));
            assert!(c.ball_drag.is_none());
            real_mouse(&mut c, Mouse::Button(button, false), at, now);
        }
        stop.set_all(vec![(Press::Field, [100, 100, 240, 140])]);
        assert_eq!(real_mouse(&mut c, Mouse::Button(0, true), (110, 110), now), (vec![], Verdict::default()));
        assert!(c.ball_drag.is_none());
    }

    #[test]
    fn a_borrowed_pointer_uses_the_users_hand_for_every_drag_event() {
        let (mut c, _) = ball();
        let now = Instant::now();
        let start = (110, 110);
        c.lease.begin(|| start, Duration::from_secs(5));
        assert!(real_mouse(&mut c, Mouse::Button(0, true), (700, 700), now).0.is_empty());
        assert_eq!(real_mouse(&mut c, Mouse::Move(10, 2), (710, 702), now), (vec![GuardEv::BallDrag { start, at: (120, 112), done: false }], Verdict { hide: true, warp: None }));
        assert_eq!(c.lease.end(), Some((120, 112)));
        assert_eq!(
            real_mouse(&mut c, Mouse::Button(0, false), (700, 700), now),
            (vec![GuardEv::BallDrag { start, at: (120, 112), done: true }], Verdict { hide: true, warp: None }),
            "the executor's old target never becomes the hand on release"
        );
    }

    #[test]
    fn an_expiring_pointer_loan_keeps_its_warp_and_the_drag_uses_that_position() {
        let (mut c, _) = ball();
        let now = Instant::now();
        let start = (110, 110);
        c.lease.begin(|| start, Duration::ZERO);
        real_mouse(&mut c, Mouse::Button(0, true), (700, 700), now);
        assert_eq!(
            real_mouse(&mut c, Mouse::Move(10, 0), (710, 700), Instant::now()),
            (vec![GuardEv::BallDrag { start, at: (120, 110), done: false }], Verdict { hide: true, warp: Some((120, 110)) })
        );
        assert_eq!(c.lease.home(), None);
    }

    #[test]
    fn injected_input_never_starts_moves_or_finishes_a_user_drag() {
        let (mut c, _) = ball();
        let now = Instant::now();
        let start = (110, 110);
        assert_eq!(c.mouse(Mouse::Button(0, true), start, true, now), (None, Verdict::default()));
        assert!(c.ball_drag.is_none());
        real_mouse(&mut c, Mouse::Button(0, true), start, now);
        for m in [Mouse::Move(40, 0), Mouse::Button(0, false), Mouse::Button(1, true)] {
            assert!(c.clicked(m, true, now).is_empty());
            assert_eq!(c.mouse(m, (150, 110), true, now), (None, Verdict::default()));
        }
        assert_eq!(real_mouse(&mut c, Mouse::Button(0, false), start, now).0, vec![GuardEv::Front(Press::Ball)]);
    }

    #[test]
    fn keyboard_or_a_second_mouse_gesture_cancels_preview_and_swallow_the_left_release() {
        let (mut c, _) = ball();
        let now = Instant::now();
        let start = (110, 110);
        real_mouse(&mut c, Mouse::Button(0, true), start, now);
        real_mouse(&mut c, Mouse::Move(10, 0), (120, 110), now);
        let (events, _, _) = c.press((ESC, 0), true, false, 0, now);
        assert_eq!(events, vec![GuardEv::BallDrag { start, at: start, done: true }]);
        assert_eq!(real_mouse(&mut c, Mouse::Button(0, false), (120, 110), now), (vec![], Verdict { hide: true, warp: None }));
        real_mouse(&mut c, Mouse::Button(0, true), start, now);
        real_mouse(&mut c, Mouse::Move(10, 0), (120, 110), now);
        assert_eq!(real_mouse(&mut c, Mouse::Button(1, true), (120, 110), now).0, vec![GuardEv::BallDrag { start, at: start, done: true }, GuardEv::Front(Press::Menu)]);
        assert_eq!(real_mouse(&mut c, Mouse::Button(0, false), (120, 110), now).0, vec![]);
    }

    #[test]
    fn a_hidden_ball_or_an_abandoned_short_press_never_opens_typing() {
        let (mut c, stop) = ball();
        let now = Instant::now();
        let start = (110, 110);
        real_mouse(&mut c, Mouse::Button(0, true), start, now);
        stop.set_all(vec![]);
        assert_eq!(real_mouse(&mut c, Mouse::Button(0, false), start, now).0, vec![]);
        stop.set_all(vec![(Press::Ball, [100, 100, 240, 140])]);
        real_mouse(&mut c, Mouse::Button(0, true), start, now);
        real_mouse(&mut c, Mouse::Move(10, 0), (120, 110), now);
        stop.set_all(vec![]);
        assert_eq!(real_mouse(&mut c, Mouse::Move(1, 0), (121, 110), now).0, vec![GuardEv::BallDrag { start, at: start, done: true }]);
        assert_eq!(real_mouse(&mut c, Mouse::Button(0, false), (121, 110), now).0, vec![]);
    }

    #[test]
    fn drag_events_never_bump_the_executor_generation() {
        for done in [false, true] {
            assert!(!interrupts(&GuardEv::BallDrag { start: (110, 110), at: (150, 130), done }));
        }
        assert!(interrupts(&GuardEv::Front(Press::Ball)));
        assert!(interrupts(&GuardEv::Halt) && interrupts(&GuardEv::Stop));
    }

    #[test]
    fn the_stop_button_swallows_its_click_and_nothing_else() {
        let stop = StopButton::default();
        let (mut c, t) = (with(Watch::default(), stop.clone()), Instant::now());
        let (press, release) = (Mouse::Button(0, true), Mouse::Button(0, false));
        let normal = |x, y| (Some(GuardEv::Takeover(Touch::Button, Some((x, y)))), Verdict::default());
        assert_eq!(c.c.mouse(press, (110, 110), false, t), normal(110, 110), "no button there");
        c.c.mouse(release, (110, 110), false, t);
        stop.set(Some([100, 100, 120, 120]));
        assert_eq!(c.c.mouse(press, (110, 110), true, t), (None, Verdict::default()), "our own click on what lies below it goes through");
        assert_eq!(c.c.mouse(press, (130, 110), false, t), normal(130, 110), "beside it");
        c.c.mouse(release, (130, 110), false, t);
        let hidden = || Verdict { hide: true, warp: None };
        assert_eq!(c.c.mouse(press, (110, 110), false, t), (Some(GuardEv::Halt), hidden()));
        assert_eq!(c.c.mouse(release, (110, 110), false, t), (None, hidden()));
        // the pointer has been borrowed while the user was about to press the button
        c.c.lease.begin(|| (110, 110), Duration::from_secs(5));
        assert_eq!(c.c.mouse(press, (700, 700), false, t), (Some(GuardEv::Halt), hidden()));
        c.c.mouse(release, (700, 700), false, t);
        c.c.lease.end();
        c.c.lease.begin(|| (500, 500), Duration::from_secs(5));
        assert_eq!(c.c.mouse(press, (110, 110), false, t).0, Some(GuardEv::Takeover(Touch::Button, None)), "our click is there, not the user's hand");
    }

    /// Paste is picked from a menu that may lie on our buttons. That is no takeover either: it is for the line the user types to us.
    #[test]
    fn the_menu_of_the_line_gets_its_clicks() {
        let stop = StopButton::default();
        stop.set_all(vec![(Press::Mic, [160, 100, 200, 144]), (Press::Field, [0, 100, 200, 144])]);
        let (mut c, t) = (with(Watch::default(), stop), Instant::now());
        let hidden = || Verdict { hide: true, warp: None };
        for (b, at, meant) in [(0, (170, 110), Some(GuardEv::Front(Press::Mic))), (1, (170, 110), Some(GuardEv::Front(Press::Menu))), (0, (170, 200), Some(GuardEv::Takeover(Touch::Button, Some((170, 200)))))] {
            let v = if at.1 < 144 { hidden() } else { Verdict::default() };
            assert_eq!(c.c.mouse(Mouse::Button(b, true), at, false, t), (meant, v));
            c.c.mouse(Mouse::Button(b, false), at, false, t);
            c.c.on_our_menu = true;
            assert_eq!(c.c.mouse(Mouse::Button(b, true), at, false, t), (None, Verdict::default()));
            assert_eq!(c.c.mouse(Mouse::Button(b, false), at, false, t), (None, Verdict::default()));
            c.c.on_our_menu = false;
        }
        for b in [0, 1] {
            assert_eq!(c.c.mouse(Mouse::Button(b, true), (20, 110), false, t), (None, Verdict::default()), "the strip gets its clicks itself");
            c.c.mouse(Mouse::Button(b, false), (20, 110), false, t);
        }
    }

    #[test]
    fn the_closing_button_swallows_its_click_and_nothing_else() {
        use crate::annotate::{Ink, tests::text};
        let ink = Ink::unseen(|_| ());
        ink.run(text("t1", (100.0, 100.0), "点这里"));
        let (mut c, t) = (with_marks(ink.watch.clone()), Instant::now());
        let (press, release) = (Mouse::Button(0, true), Mouse::Button(0, false));
        let normal = |x, y| (Some(GuardEv::Takeover(Touch::Button, Some((x, y)))), Verdict::default());
        assert_eq!(c.c.mouse(press, (110, 110), false, t), normal(110, 110), "no button yet, and the text lets the click through");
        c.c.mouse(release, (110, 110), false, t);
        // the mouse moves onto the text; the button appears on the corner
        c.c.mouse(Mouse::Move(1, 0), (110, 110), false, t);
        let corner = (0..100).find_map(|_| {
            std::thread::sleep(Duration::from_millis(10));
            (100..400).find(|&x| ink.watch.button_at(x, 100).is_some()).map(|x| (x + 11, 100))
        });
        let corner = corner.expect("a button is shown");
        assert_eq!(c.c.mouse(press, (110, 125), false, t), normal(110, 125), "the rest of the text still lets clicks through");
        c.c.mouse(release, (110, 125), false, t);
        assert_eq!(c.c.mouse(press, corner, true, t), (None, Verdict::default()), "our own clicks never close anything");
        assert_eq!(c.c.mouse(Mouse::Button(1, true), corner, false, t), normal(corner.0, corner.1), "nor does the right button");
        c.c.mouse(Mouse::Button(1, false), corner, false, t);
        let hidden = || Verdict { hide: true, warp: None };
        assert_eq!(c.c.mouse(press, corner, false, t), (Some(GuardEv::Close("t1".into())), Verdict { hide: true, warp: None }));
        assert_eq!(c.c.mouse(release, corner, false, t), (None, hidden()), "the program below hears nothing of it");
        assert_eq!(c.c.mouse(release, corner, false, t), (None, Verdict::default()));
        // while the executor has the pointer, the user's press is about something else
        c.c.lease.begin(|| (7, 7), Duration::from_secs(5));
        assert_eq!(c.c.mouse(press, corner, false, t).0, Some(GuardEv::Takeover(Touch::Button, None)));
    }

    #[test]
    fn an_incomplete_hotkey_is_explained_and_never_pauses() {
        let (mut c, t) = (core(), Instant::now());
        let f9 = vk("f9").unwrap();
        assert_eq!(c.key(f9, true, false, t), (Some(GuardEv::Takeover(Touch::Key, None)), false), "plain F9 is for the program in front");
        c.key(0xA2, true, false, t);
        c.key(0xA4, true, false, t);
        assert_eq!(c.key(f9, true, false, t), (Some(GuardEv::Miss { missing: 4, extra: 0 }), false));
        c.key(0xA0, true, false, t);
        c.key(0x5B, true, false, t);
        assert_eq!(c.key(f9, true, false, t).0, Some(GuardEv::Miss { missing: 0, extra: 8 }));
        c.key(0x5B, false, false, t);
        assert_eq!(c.key(f9, true, false, t).0, Some(GuardEv::Toggle));
    }

    #[test]
    fn the_key_to_talk_is_ours_from_press_to_release() {
        let mut c = core();
        let (t, ms, f8) = (Instant::now(), Duration::from_millis, vk("f8").unwrap());
        assert_eq!(c.key(f8, true, false, t), (Some(GuardEv::Takeover(Touch::Key, None)), false), "nobody talks with it while Live listens");
        c.c = c.c.talking_with(vk("f8").map(Hold::Key));
        assert_eq!(c.key(f8, false, false, t), (None, false));
        assert_eq!(c.key(f8, true, false, t), (Some(GuardEv::Talk(true)), true));
        for n in 1..60 {
            assert_eq!(c.key(f8, true, false, t + ms(500 + n * 33)), (None, true), "it repeats while it is down");
        }
        let t = t + ms(2600);
        assert_eq!(c.key(vk("a").unwrap(), true, false, t).0, Some(GuardEv::Takeover(Touch::Key, None)), "other keys mean what they always do");
        assert_eq!(c.key(f8, false, false, t), (Some(GuardEv::Talk(false)), true));
        assert_eq!(c.key(f8, false, false, t), (None, false));
        // nobody saw it go up
        c.key(f8, true, false, t);
        assert_eq!(c.key(f8, true, false, t + ms(9000)), (Some(GuardEv::Talk(true)), true));
        c.key(f8, false, false, t + ms(9100));
        // shift+F8 is for the program in front; but we may be holding shift for the model
        c.key(0xA0, true, false, t);
        assert_eq!(c.key(f8, true, false, t).0, Some(GuardEv::Takeover(Touch::Key, None)));
        c.c.lease.hold_keys(true);
        assert_eq!(c.key(f8, true, false, t), (Some(GuardEv::Talk(true)), true));
        assert_eq!(c.key(f8, false, true, t), (None, false), "the model lets go of its own");
    }

    #[test]
    fn a_key_at_the_right_or_a_side_button_can_be_held_as_well() {
        let (mut c, t, s) = (core(), Instant::now(), Duration::from_millis);
        for (key, left) in [(crate::keys::RIGHT_CTRL, 0xA2), (RIGHT_ALT, 0xA4)] {
            c.c = c.c.talking_with(Some(Hold::Key(key)));
            assert_eq!(c.key(key, true, false, t), (Some(GuardEv::Talk(true)), true));
            assert_eq!(c.key(key, true, false, t + s(600)), (None, true));
            assert_eq!(c.held, 0, "nobody else knows that it is down, so no letter becomes a shortcut");
            assert_eq!(c.key(vk("a").unwrap(), true, true, t), (None, false), "the model types");
            assert_eq!(c.key(key, false, false, t + s(900)), (Some(GuardEv::Talk(false)), true));
            assert_eq!(c.key(left, true, false, t), (None, false), "the one at the left is what it always was");
            c.key(left, false, false, t);
            assert_eq!(c.c.half_of_altgr(0xA2, 0x21D), key == RIGHT_ALT);
            assert!(!c.c.half_of_altgr(0xA2, 0x1D));
        }
        c.c = c.c.talking_with(Some(Hold::Key(MOUSE5)));
        let hidden = |e| (Some(e), Verdict { hide: true, warp: None });
        assert_eq!(c.mouse(Mouse::Button(4, true), false, t), hidden(GuardEv::Talk(true)));
        assert_eq!(c.mouse(Mouse::Button(0, true), false, t).0, Some(GuardEv::Takeover(Touch::Button, Some((0, 0)))));
        c.c.lease.begin(|| (7, 7), Duration::from_secs(5));
        assert_eq!(c.mouse(Mouse::Button(4, false), false, t), hidden(GuardEv::Talk(false)), "also while the pointer is on loan");
        c.c.lease.end();
        assert_eq!(c.mouse(Mouse::Button(4, false), false, t), (None, Verdict::default()));
        assert_eq!(c.mouse(Mouse::Button(3, true), false, t), (Some(GuardEv::Takeover(Touch::Button, Some((0, 0)))), Verdict::default()), "the other one");
        assert_eq!(c.mouse(Mouse::Button(4, true), true, t), (None, Verdict::default()), "the model cannot talk for the user");
    }

    #[test]
    fn modifiers_together_can_be_held_to_talk() {
        let (mut c, t, f9) = (core().c.talking_with(crate::keys::to_hold("ctrl+alt")), Instant::now(), vk("f9").unwrap());
        assert_eq!(c.press((0xA2, 0), true, false, 0, t), (vec![], false, vec![]));
        assert_eq!(c.press((0xA4, 0), true, false, 1, t), (vec![GuardEv::Talk(true)], true, vec![(0xA2, false)]));
        assert_eq!(c.press((vk("a").unwrap(), 0), true, true, 0, t), (vec![], false, vec![]), "the model types");
        assert_eq!(c.press((ESC, 0), true, false, 0, t), (vec![], false, vec![]), "a plain Esc, and the user goes on talking");
        assert_eq!(c.press((0xAF, 0), true, false, 0, t), (vec![], false, vec![]));
        // the hotkey for the session begins with the same two
        assert_eq!(c.press((0xA0, 0), true, false, 0, t), (vec![GuardEv::NoTalk], true, vec![(0xA2, true), (0xA4, true), (0xA0, true)]));
        assert_eq!(c.press((f9, 0), true, false, 7, t), (vec![GuardEv::Toggle], true, vec![]));
        for k in [f9, 0xA0, 0xA4, 0xA2] {
            c.press((k, 0), false, false, 7, t);
        }
        // a shortcut of another program: it is one, and it takes over
        c.press((0xA2, 0), true, false, 0, t);
        c.press((0xA4, 0), true, false, 1, t);
        let a = vk("a").unwrap();
        assert_eq!(c.press((a, 0), true, false, 0, t), (vec![GuardEv::NoTalk, GuardEv::Takeover(Touch::Key, None)], true, vec![(0xA2, true), (0xA4, true), (a, true)]));
        assert_eq!(c.press((a, 0), false, false, 3, t), (vec![], false, vec![]));
    }

    /// The executor goes on while the user talks, so the key may go down in the very moment in which they press Ctrl+C.
    #[test]
    fn a_shortcut_of_our_own_does_not_get_in_the_way_of_talking() {
        let (mut c, t, f8, ctrl) = (core(), Instant::now(), vk("f8").unwrap(), 0xA2);
        c.c = c.c.talking_with(vk("f8").map(Hold::Key));
        c.key(ctrl, true, true, t);
        assert_eq!(c.key(f8, true, false, t), (Some(GuardEv::Talk(true)), true));
        c.key(vk("c").unwrap(), true, true, t);
        c.key(ctrl, false, true, t);
        assert_eq!(c.key(f8, false, false, t), (Some(GuardEv::Talk(false)), true));
        // the user's own Ctrl still makes it a shortcut for the program in front
        c.key(ctrl, true, false, t);
        assert_eq!(c.key(f8, true, false, t).0, Some(GuardEv::Takeover(Touch::Key, None)));
    }

    #[test]
    fn injected_input_is_ours() {
        let (mut c, t) = (core(), Instant::now());
        assert_eq!(c.key(vk("a").unwrap(), true, true, t), (None, false));
        assert_eq!(c.key(ESC, true, true, t), (None, false));
        assert_eq!(c.key(ESC, true, true, t), (None, false));
        for m in [Mouse::Button(0, true), Mouse::Wheel, Mouse::Move(500, 0)] {
            assert_eq!(c.mouse(m, true, t), (None, Verdict::default()));
        }
    }

    #[test]
    fn moving_is_free_clicking_and_typing_take_over() {
        let (mut c, t) = (core(), Instant::now());
        for _ in 0..50 {
            assert_eq!(c.mouse(Mouse::Move(90, 40), false, t), (None, Verdict::default()));
        }
        assert_eq!(c.mouse(Mouse::Button(0, true), false, t).0, Some(GuardEv::Takeover(Touch::Button, Some((0, 0)))));
        assert_eq!(c.mouse(Mouse::Button(0, false), false, t), (None, Verdict::default()), "letting go is not a second click");
        assert_eq!(c.mouse(Mouse::Wheel, false, t).0, Some(GuardEv::Takeover(Touch::Wheel, Some((0, 0)))));
        assert_eq!(c.key(vk("a").unwrap(), true, false, t), (Some(GuardEv::Takeover(Touch::Key, None)), false));
        assert_eq!(c.key(0xAF, true, false, t), (None, false), "volume");
    }

    #[test]
    fn the_last_touch_is_remembered_but_no_movement() {
        let long = Duration::from_secs(9);
        let used = |c: &Desk| (c.c.lease.just_used(long, Duration::ZERO), c.c.lease.just_used(Duration::ZERO, long));
        let (mut c, t) = (core(), Instant::now());
        c.mouse(Mouse::Move(90, 40), false, t);
        c.mouse(Mouse::Button(0, true), true, t);
        c.key(vk("a").unwrap(), true, true, t);
        assert!(used(&c) == (false, false) && c.c.lease.in_use(long), "neither a movement nor what we do ourselves");
        c.key(vk("a").unwrap(), true, false, t);
        assert_eq!(used(&c), (false, true));
        c.mouse(Mouse::Wheel, false, t);
        assert_eq!(used(&c), (true, true));
        // a button that is let go after a long way counts again
        let mut c = core();
        c.mouse(Mouse::Button(0, false), false, t);
        assert_eq!(used(&c), (true, false));
    }

    #[test]
    fn a_click_during_a_loan_is_hidden_as_a_whole() {
        let (mut c, t) = (core(), Instant::now());
        c.c.lease.begin(|| (7, 7), Duration::from_secs(5));
        let (ev, v) = c.mouse(Mouse::Button(1, true), false, t);
        assert_eq!((ev, v), (Some(GuardEv::Takeover(Touch::Button, None)), Verdict { hide: true, warp: None }));
        assert_eq!(c.c.lease.end(), Some((7, 7)));
        assert!(c.mouse(Mouse::Button(1, false), false, t).1.hide);
        assert!(!c.mouse(Mouse::Button(1, false), false, t).1.hide);
        assert!(!c.mouse(Mouse::Button(1, true), false, t).1.hide, "the next click is a normal one");
    }

    #[test]
    fn while_we_hold_keys_the_user_makes_no_shortcut_by_accident() {
        let (mut c, t) = (core(), Instant::now());
        c.c.lease.hold_keys(true);
        let w = vk("w").unwrap();
        assert_eq!(c.key(w, true, true, t), (None, false), "our own keys go through");
        assert_eq!(c.key(w, true, false, t), (Some(GuardEv::Takeover(Touch::Key, None)), true), "ctrl+w would have closed something");
        // the executor lets go at once, and only this one press is lost
        c.c.lease.hold_keys(false);
        assert_eq!((c.key(w, true, false, t), c.key(w, false, false, t)), ((None, true), (None, true)));
        assert_eq!(c.key(w, true, false, t), (Some(GuardEv::Takeover(Touch::Key, None)), false));
        c.c.lease.hold_keys(true);
        let (ev, v) = c.mouse(Mouse::Button(0, true), false, t);
        assert_eq!((ev, v.hide), (Some(GuardEv::Takeover(Touch::Button, None)), true));
        c.c.lease.hold_keys(false);
        assert!(c.mouse(Mouse::Button(0, false), false, t).1.hide && !c.mouse(Mouse::Button(0, true), false, t).1.hide);
        c.c.lease.hold_keys(true);
        assert!(c.mouse(Mouse::Wheel, false, t).1.hide, "or it would zoom");
    }

    #[test]
    fn double_esc_stops_and_a_single_one_does_nothing() {
        let (mut c, t) = (core(), Instant::now());
        let s = Duration::from_millis;
        assert_eq!(c.key(ESC, true, false, t), (None, false));
        assert_eq!(c.key(ESC, true, false, t + s(900)).0, Some(GuardEv::Stop));
        assert_eq!(c.key(ESC, true, false, t + s(3000)).0, None);
        assert_eq!(c.key(ESC, true, false, t + s(4200)).0, None, "too slow");
    }

    #[test]
    fn own_hotkeys_need_real_keys_and_do_not_leak() {
        let (mut c, t) = (core(), Instant::now());
        for k in [0xA2, 0xA4, 0xA0] {
            assert_eq!(c.key(k, true, false, t), (None, false), "modifiers alone are not a takeover");
        }
        let f9 = vk("f9").unwrap();
        assert_eq!(c.key(f9, true, false, t), (Some(GuardEv::Toggle), true));
        assert_eq!(c.key(f9, true, false, t), (None, true), "auto-repeat");
        assert_eq!(c.key(f9, false, false, t), (None, true));
        assert_eq!(c.key(vk("enter").unwrap(), true, false, t), (Some(GuardEv::Confirm), true));
        c.key(0xA0, false, false, t);
        assert_eq!(c.key(f9, true, false, t), (Some(GuardEv::Miss { missing: 4, extra: 0 }), false), "shift was released");
        let mut c = core();
        for k in [0xA2, 0xA4, 0xA0, f9] {
            c.key(k, true, false, t);
        }
        c.key(0xA2, false, false, t);
        assert_eq!(c.key(f9, true, false, t), (None, true), "the hotkey itself never pauses, even when let go in a strange order");
        let mut c = core();
        for k in [0xA2, 0xA4, 0xA0] {
            c.key(k, true, true, t);
        }
        assert_eq!(c.key(vk("enter").unwrap(), true, true, t), (None, false), "the model cannot confirm for the user");
    }
}
