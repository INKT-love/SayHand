//! The icon beside the clock with its menu. The window behind it is never seen. It also finds out that the program was started once more.
use crate::app::App;
use crate::config::TrayMode;
use crate::ui::t;
use anyhow::{Context, Result};
use std::cell::RefCell;
use std::sync::Arc;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

const CLASS: PCWSTR = w!("sayhand tray");
/// Messages to our window: from the icon, from a second start, and that the icon has to look different.
const ICON: u32 = WM_APP + 1;
const AGAIN: u32 = WM_APP + 2;
const LOOK: u32 = WM_APP + 3;
const LEAVE: u32 = WM_APP + 4;
/// The ball was pressed with the right button.
const BALL: u32 = WM_APP + 5;

/// The icon was picked with the keyboard.
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;

const SETTINGS: usize = 1;
const PAUSE: usize = 2;
const QUIT: usize = 3;
const HIDE: usize = 4;
const RESET: usize = 5;

/// Numbers of the icons in the program file, see build.rs.
pub const COLORED: u16 = 1;
pub const PALE: u16 = 2;

struct Tray {
    app: Arc<App>,
    /// Windows sends it when the taskbar is there again, without our icon.
    reborn: u32,
    /// Explorer owns the actual icon; our message window stays even without it.
    present: bool,
}

thread_local! {
    static TRAY: RefCell<Option<Tray>> = const { RefCell::new(None) };
}

/// The icon of the program, so many pixels wide.
pub fn icon(which: u16, side: i32) -> Option<HICON> {
    unsafe {
        let module = GetModuleHandleW(None).ok()?;
        let h = LoadImageW(Some(module.into()), PCWSTR(which as usize as *const u16), IMAGE_ICON, side, side, LR_DEFAULTCOLOR).ok()?;
        Some(HICON(h.0))
    }
}

/// The window of the program that is running already.
pub fn other() -> Option<HWND> {
    unsafe { FindWindowW(CLASS, None) }.ok().filter(|h| !h.is_invalid())
}

/// The user has started the program although it is running: they are looking for it.
pub fn wake(h: HWND) {
    unsafe {
        let mut id = 0;
        GetWindowThreadProcessId(h, Some(&mut id));
        // it may bring its window to the front, which only we could at this moment
        let _ = AllowSetForegroundWindow(id);
        let _ = PostMessageW(Some(h), AGAIN, WPARAM(0), LPARAM(0));
    }
}

/// The icon should look like what goes on now.
pub fn refresh(h: isize) {
    let _ = unsafe { PostMessageW(Some(HWND(h as *mut _)), LOOK, WPARAM(0), LPARAM(0)) };
}

/// Where the mouse is now.
pub fn menu_of_the_ball(h: isize) {
    let _ = unsafe { PostMessageW(Some(HWND(h as *mut _)), BALL, WPARAM(0), LPARAM(0)) };
}

pub fn leave(h: isize) {
    let _ = unsafe { PostMessageW(Some(HWND(h as *mut _)), LEAVE, WPARAM(0), LPARAM(0)) };
}

fn data(h: HWND, pale: bool) -> NOTIFYICONDATAW {
    let mut d = NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: h, uID: 1, uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP, uCallbackMessage: ICON, ..Default::default() };
    d.hIcon = icon(if pale { PALE } else { COLORED }, unsafe { GetSystemMetrics(SM_CXSMICON) }).unwrap_or_default();
    for (to, from) in d.szTip.iter_mut().zip("SayHand".encode_utf16()) {
        *to = from;
    }
    d
}

fn put(h: HWND, how: NOTIFY_ICON_MESSAGE, pale: bool) -> bool {
    unsafe {
        let mut d = data(h, pale);
        let done = Shell_NotifyIconW(how, &d).as_bool();
        if done && how == NIM_ADD {
            d.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &d);
        }
        let _ = DestroyIcon(d.hIcon);
        done
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum IconChange {
    Keep,
    Add,
    Modify,
    Delete,
}

fn icon_change(present: bool, mode: TrayMode, active: bool, reborn: bool) -> IconChange {
    let wanted = match mode {
        TrayMode::Always => true,
        TrayMode::Active => active,
        TrayMode::Never => false,
    };
    match (present && !reborn, wanted) {
        (false, false) => IconChange::Keep,
        (false, true) => IconChange::Add,
        (true, true) => IconChange::Modify,
        (true, false) => IconChange::Delete,
    }
}

fn update(h: HWND, app: &App, reborn: bool) {
    let present = TRAY.with_borrow(|tray| tray.as_ref().is_some_and(|tray| tray.present));
    // No RefCell borrow across calls into Windows: those may call our window.
    let now = match icon_change(present, app.tray_mode(), app.tray_active(), reborn) {
        IconChange::Keep if reborn => false,
        IconChange::Keep => return,
        IconChange::Add => put(h, NIM_ADD, app.paused()),
        IconChange::Modify => put(h, NIM_MODIFY, app.paused()) || put(h, NIM_ADD, app.paused()),
        IconChange::Delete => !put(h, NIM_DELETE, false),
    };
    TRAY.with_borrow_mut(|tray| {
        if let Some(tray) = tray.as_mut() {
            tray.present = now;
        }
    });
}

#[derive(Clone, Copy)]
struct MenuState {
    hidden: bool,
    busy: bool,
    running: bool,
    paused: bool,
}

/// What can be picked, in this order; the empty line stands before the last one. False: not now.
fn entries(state: MenuState, full: bool) -> Vec<(usize, &'static str, bool)> {
    let mut all = vec![(SETTINGS, t("设置", "Settings"), true)];
    // The usual short ball menu stays short while the tray can offer these.
    if full {
        all.push((PAUSE, if state.running && state.paused { t("继续", "Resume") } else { t("暂停", "Pause") }, state.running));
    }
    all.push((HIDE, if state.hidden { t("显示", "Show") } else { t("隐藏", "Hide") }, state.hidden || !state.busy));
    all.push((RESET, t("重置位置", "Reset position"), true));
    if full {
        all.push((QUIT, t("退出", "Quit"), true));
    }
    all
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct MenuPlace {
    at: (i32, i32),
    above: bool,
    exclude: Option<[i32; 4]>,
}

fn valid([left, top, right, bottom]: [i32; 4]) -> bool {
    left < right && top < bottom
}

/// Prefer the side with room, including on monitors with negative coordinates.
/// The exclusion rectangle also prevents Windows' edge correction from moving
/// the popup back over buttons whose mouse hook would swallow menu clicks.
fn ball_place(at: (i32, i32), bounds: Option<[i32; 4]>, work: Option<[i32; 4]>) -> MenuPlace {
    let Some([left, top, right, bottom]) = bounds.filter(|r| valid(*r)) else {
        return MenuPlace { at: (at.0, at.1.saturating_add(6)), above: false, exclude: None };
    };
    let exclude = [left.saturating_sub(6), top.saturating_sub(6), right.saturating_add(6), bottom.saturating_add(6)];
    let work = work.filter(|r| valid(*r));
    let above = work.is_some_and(|[_, top, _, bottom]| (exclude[1] as i64 - top as i64).max(0) > (bottom as i64 - exclude[3] as i64).max(0));
    let x = work.map_or(at.0, |r| at.0.clamp(r[0], r[2] - 1));
    MenuPlace { at: (x, if above { exclude[1] } else { exclude[3] }), above, exclude: Some(exclude) }
}

fn work_area(at: (i32, i32)) -> Option<[i32; 4]> {
    let monitor = unsafe { MonitorFromPoint(POINT { x: at.0, y: at.1 }, MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    if monitor.is_invalid() || !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        return None;
    }
    let r = info.rcWork;
    Some([r.left, r.top, r.right, r.bottom])
}

fn menu(h: HWND, app: &App, place: MenuPlace, ball: bool) -> usize {
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return 0 };
        let icon_present = TRAY.with_borrow(|tray| tray.as_ref().is_some_and(|tray| tray.present));
        for (id, name, possible) in entries(MenuState { hidden: app.hidden(), busy: app.busy(), running: app.running(), paused: app.paused() }, !ball || !icon_present) {
            if id == QUIT {
                let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
            }
            let _ = AppendMenuW(m, if possible { MF_STRING } else { MF_STRING | MF_GRAYED }, id, &HSTRING::from(name));
        }
        if ball {
            crate::type_box::menu_opens();
        }
        // otherwise it would stay open when the user clicks somewhere else
        let _ = SetForegroundWindow(h);
        let alignment = if place.above { TPM_BOTTOMALIGN } else { TPM_TOPALIGN };
        let exclude = place.exclude.map(|[left, top, right, bottom]| TPMPARAMS { cbSize: size_of::<TPMPARAMS>() as u32, rcExclude: RECT { left, top, right, bottom } });
        let picked = TrackPopupMenuEx(m, (TPM_RETURNCMD | TPM_RIGHTBUTTON | alignment).0, place.at.0, place.at.1, h, exclude.as_ref().map(|p| p as *const _));
        if ball {
            crate::type_box::menu_closed(h, picked.0 != 0);
        }
        let _ = PostMessageW(Some(h), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(m);
        picked.0 as usize
    }
}

fn picked(app: &Arc<App>, what: usize) {
    match what {
        SETTINGS => app.settings(""),
        PAUSE => app.pause(!app.paused()),
        HIDE if app.hidden() => app.hide(false),
        // it may have begun to work while the menu was open
        HIDE => app.dismiss(),
        RESET => {
            if app.reset_ball().is_err() {
                crate::ui::note(t("未能重置小球位置，请检查设置文件。", "Could not reset the ball position. Check the settings file."));
            }
        }
        QUIT => unsafe { PostQuitMessage(0) },
        _ => {}
    }
}

unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let Some((app, reborn)) = TRAY.with_borrow(|t| t.as_ref().map(|t| (t.app.clone(), t.reborn))) else {
        return unsafe { DefWindowProcW(h, m, w, l) };
    };
    match m {
        ICON if matches!(l.0 as u32 & 0xFFFF, WM_CONTEXTMENU | NIN_SELECT | NIN_KEYSELECT) => {
            let at = ((w.0 & 0xFFFF) as i16 as i32, (w.0 >> 16 & 0xFFFF) as i16 as i32);
            picked(&app, menu(h, &app, MenuPlace { at, above: true, exclude: None }, false));
        }
        BALL => {
            let mut p = POINT::default();
            let _ = unsafe { GetCursorPos(&mut p) };
            let at = (p.x, p.y);
            picked(&app, menu(h, &app, ball_place(at, app.buttons.bounds(), work_area(at)), true));
        }
        AGAIN => {
            app.hide(false);
            app.settings("");
        }
        LOOK => update(h, &app, false),
        WM_DISPLAYCHANGE | WM_SETTINGCHANGE => app.display_changed(),
        LEAVE => unsafe { PostQuitMessage(0) },
        // Windows shuts down and waits a few seconds for us
        WM_ENDSESSION if w.0 != 0 => app.quit(),
        _ if reborn != 0 && m == reborn => update(h, &app, true),
        _ => return unsafe { DefWindowProcW(h, m, w, l) },
    }
    LRESULT(0)
}

/// Until the user wants to leave.
pub fn serve(app: Arc<App>) -> Result<()> {
    unsafe {
        let module = GetModuleHandleW(None)?;
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(proc), hInstance: module.into(), lpszClassName: CLASS, ..Default::default() });
        // no window only for messages: those do not hear that the taskbar is there again
        let h = CreateWindowExW(WS_EX_TOOLWINDOW, CLASS, w!("SayHand"), WS_POPUP, 0, 0, 0, 0, None, None, Some(module.into()), None).context("无法创建托盘图标")?;
        TRAY.set(Some(Tray { app: app.clone(), reborn: RegisterWindowMessageW(w!("TaskbarCreated")), present: false }));
        update(h, &app, false);
        app.tray_is(h.0 as isize);
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            DispatchMessageW(&m);
        }
        app.tray_is(0);
        put(h, NIM_DELETE, false);
        let _ = DestroyWindow(h);
        TRAY.set(None);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_tray_mode_adds_updates_and_removes_only_when_it_should() {
        assert_eq!(icon_change(false, TrayMode::Always, false, false), IconChange::Add);
        assert_eq!(icon_change(true, TrayMode::Always, false, false), IconChange::Modify);
        assert_eq!(icon_change(false, TrayMode::Active, false, false), IconChange::Keep);
        assert_eq!(icon_change(false, TrayMode::Active, true, false), IconChange::Add);
        assert_eq!(icon_change(true, TrayMode::Active, true, false), IconChange::Modify);
        assert_eq!(icon_change(true, TrayMode::Active, false, false), IconChange::Delete);
        for active in [false, true] {
            assert_eq!(icon_change(false, TrayMode::Never, active, false), IconChange::Keep);
            assert_eq!(icon_change(true, TrayMode::Never, active, false), IconChange::Delete);
        }
    }

    #[test]
    fn explorer_recreation_respects_hidden_modes_instead_of_always_adding() {
        for present in [false, true] {
            assert_eq!(icon_change(present, TrayMode::Always, false, true), IconChange::Add);
            assert_eq!(icon_change(present, TrayMode::Active, true, true), IconChange::Add);
            assert_eq!(icon_change(present, TrayMode::Active, false, true), IconChange::Keep);
            assert_eq!(icon_change(present, TrayMode::Never, true, true), IconChange::Keep);
        }
    }

    #[test]
    fn the_short_ball_menu_keeps_reset_and_the_full_menu_keeps_pause_and_quit() {
        let state = MenuState { hidden: false, busy: false, running: true, paused: false };
        let ids = |full| entries(state, full).iter().map(|entry| entry.0).collect::<Vec<_>>();
        assert_eq!(ids(false), [SETTINGS, HIDE, RESET]);
        assert_eq!(ids(true), [SETTINGS, PAUSE, HIDE, RESET, QUIT]);
        for full in [false, true] {
            let reset = entries(state, full).into_iter().find(|entry| entry.0 == RESET).unwrap();
            assert!(reset.2 && ["重置位置", "Reset position"].contains(&reset.1));
        }
    }

    #[test]
    fn busy_state_blocks_hiding_but_keeps_recovery_and_exit() {
        let state = MenuState { hidden: false, busy: true, running: true, paused: false };
        let all = entries(state, true);
        assert!(!all.iter().find(|entry| entry.0 == HIDE).unwrap().2);
        for id in [SETTINGS, PAUSE, RESET, QUIT] {
            assert!(all.iter().find(|entry| entry.0 == id).unwrap().2);
        }
        let shown = entries(MenuState { hidden: true, running: false, ..state }, true);
        assert!(shown.iter().find(|entry| entry.0 == HIDE).unwrap().2);
        assert!(!shown.iter().find(|entry| entry.0 == PAUSE).unwrap().2);
    }

    #[test]
    fn a_top_ball_menu_starts_below_every_clickable_part() {
        let place = ball_place((940, 40), Some([900, 10, 1300, 100]), Some([0, 0, 1920, 1040]));
        assert!(!place.above);
        assert_eq!(place.at, (940, 106));
        assert_eq!(place.exclude, Some([894, 4, 1306, 106]));
    }

    #[test]
    fn a_bottom_ball_menu_grows_upward_clear_of_the_ball() {
        let place = ball_place((950, 1000), Some([900, 960, 1300, 1038]), Some([0, 0, 1920, 1040]));
        assert!(place.above);
        assert_eq!(place.at, (950, 954));
        assert_eq!(place.exclude, Some([894, 954, 1306, 1044]));
    }

    #[test]
    fn menu_placement_uses_the_current_monitors_work_area_and_negative_coordinates() {
        let place = ball_place((-1500, -120), Some([-1600, -180, -1200, -100]), Some([-1920, -1080, 0, -80]));
        assert!(place.above);
        assert_eq!(place.at, (-1500, -186));
        assert_eq!(place.exclude, Some([-1606, -186, -1194, -94]));
        let invalid = ball_place((20, 30), Some([100, 100, 20, 20]), None);
        assert_eq!(invalid, MenuPlace { at: (20, 36), above: false, exclude: None });
    }
}
