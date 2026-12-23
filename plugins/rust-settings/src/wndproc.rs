//! Main Win32 window procedure (`proc`) handling paint, timers, input, gestures, and async notifications.

use crate::*;
use std::ptr::null;
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    NetworkManagement::WiFi::wlan_notification_acm_connection_complete,
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

pub(crate) unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if msg == winrust_common::style::msg() {
            winrust_common::style::reload(); // the style or UI font changed: repaint in it
            frame(hwnd);
            winrust_common::icons::apply(hwnd, 1);
            sync_ui_font_row(hwnd);
            return 0;
        }
        if msg == winrust_common::shortcuts::msg() {
            winrust_common::shortcuts::reload();
            if APP.with_borrow(|a| a.page == SHORTCUTS_PAGE) {
                refresh_page(hwnd);
            } else {
                InvalidateRect(hwnd, null(), 0);
            }
            return 0;
        }
        match msg {
            WM_PAINT => {
                paint(hwnd);
                0
            }
            WM_ERASEBKGND => 1,
            WM_SIZE | WM_SETTINGCHANGE => {
                clamp_scroll(hwnd, 0);
                let (ed, dpi) = APP.with_borrow(|a| (a.edit, a.dpi));
                let search = GetDlgItem(hwnd, APP_SEARCH);
                if ed != 0 || !search.is_null() {
                    let mut rc: RECT = std::mem::zeroed();
                    GetClientRect(hwnd, &mut rc);
                    let (field, e) = if ed != 0 { (ed as HWND, bar(rc.right, rc.bottom, dpi).1) } else { (search, search_rect(rc.right, dpi).1) };
                    MoveWindow(field, e.left, e.top, e.right - e.left, e.bottom - e.top, 1);
                }
                InvalidateRect(hwnd, null(), 0); // a changed theme repaints in it
                0
            }
            WM_COMMAND if wp & 0xffff == APP_SEARCH as usize && wp >> 16 == EN_CHANGE as usize && lp != 0 && GetDlgItem(hwnd, APP_SEARCH) == lp as HWND => {
                let text = edit_text(lp);
                APP.with_borrow_mut(|a| filter_apps(a, &text));
                refresh_page(hwnd);
                0
            }
            WM_CTLCOLOREDIT => {
                let t = theme();
                SetTextColor(wp as HDC, t.fg);
                let bg = if GetDlgCtrlID(lp as HWND) == APP_SEARCH { t.card } else { t.bg };
                SetBkColor(wp as HDC, bg);
                SetDCBrushColor(wp as HDC, bg);
                GetStockObject(DC_BRUSH) as LRESULT
            }
            WM_EDIT_KEY => {
                if wp == VK_RETURN as usize {
                    submit_prompt(hwnd);
                } else {
                    close_prompt(hwnd);
                    APP.with_borrow_mut(|a| a.msg = None);
                    InvalidateRect(hwnd, null(), 0);
                }
                0
            }
            wifi::WM_WIFI => {
                if wp as i32 == wlan_notification_acm_connection_complete && lp != 0 {
                    let (reason, profile) = *Box::from_raw(lp as *mut (u32, String));
                    // only the connection this window started: Windows also reports its own automatic ones
                    if let Some((ssid, prof, new)) = APP.with_borrow_mut(|a| a.connecting.take_if(|c| c.1 == profile)) {
                        KillTimer(hwnd, 3);
                        let m = (reason != 0).then(|| {
                            if new {
                                wifi::forget(&prof); // a wrong password is not kept: the next click asks again
                            }
                            tf!("Не удалось подключиться к «{}»: {}", "Could not connect to \"{}\": {}", ja: "「{}」に接続できませんでした: {}", pt: "Não foi possível conectar a \"{}\": {}", zh: "无法连接到“{}”：{}", es: "No se pudo conectar a «{}»: {}", de: "Verbindung mit „{}“ nicht möglich: {}", fr: "Impossible de se connecter à « {} » : {}", tr: "\"{}\" ağına bağlanılamadı: {}", tw: "無法連線至「{}」：{}", uk: "Не вдалося підключитися до «{}»: {}", ssid, wifi::reason_text(reason))
                        });
                        APP.with_borrow_mut(|a| a.msg = m);
                    }
                }
                if APP.with_borrow(|a| a.page == NET_PAGE) {
                    refresh_page(hwnd);
                }
                0
            }
            WM_NOTE => {
                let m = *Box::from_raw(lp as *mut String);
                APP.with_borrow_mut(|a| a.msg = Some(m));
                SetTimer(hwnd, MSG_TIMER, MSG_MS, None);
                refresh_page(hwnd);
                0
            }
            WM_REFRESH => {
                if let Some(m) = bt::take_note() {
                    APP.with_borrow_mut(|a| a.msg = Some(m));
                    SetTimer(hwnd, MSG_TIMER, MSG_MS, None);
                }
                refresh_page(hwnd);
                0
            }
            frame::WM_ANIM_TICK => {
                frame::ack_tick();
                InvalidateRect(hwnd, null(), 0);
                0
            }
            WM_TIMER if wp == MSG_TIMER => {
                KillTimer(hwnd, MSG_TIMER);
                let cleared = APP.with_borrow_mut(|a| a.prompt.is_none() && a.connecting.is_none() && a.msg.take().is_some());
                if cleared {
                    InvalidateRect(hwnd, null(), 0);
                }
                0
            }
            WM_TIMER if wp == 3 => {
                KillTimer(hwnd, 3);
                if let Some((ssid, ..)) = APP.with_borrow_mut(|a| a.connecting.take()) {
                    APP.with_borrow_mut(|a| a.msg = Some(tf!("«{}» не ответила за 30 с", "\"{}\" did not answer in 30 s", ja: "「{}」が 30 秒以内に応答しませんでした", pt: "\"{}\" não respondeu em 30 s", zh: "“{}”在 30 s 内未响应", es: "«{}» no respondió en 30 s", de: "„{}“ hat nicht innerhalb von 30 s geantwortet", fr: "« {} » n’a pas répondu en 30 s", tr: "\"{}\" 30 saniyede yanıt vermedi", tw: "「{}」在 30 秒內未回應", uk: "«{}» не відповіла за 30 с", ssid)));
                    InvalidateRect(hwnd, null(), 0);
                }
                0
            }
            WM_TIMER if wp == 4 => {
                if APP.with_borrow(|a| a.pick.as_ref().is_none_or(|pk| pk.t0.elapsed().as_millis() > 220)) {
                    KillTimer(hwnd, 4);
                }
                InvalidateRect(hwnd, null(), 0);
                0
            }
            WM_MOUSEWHEEL if APP.with_borrow(|a| a.pick.is_some()) => {
                // the wheel scrolls an open list instead of the page
                let up = (wp >> 16) as i16 > 0;
                APP.with_borrow_mut(|a| {
                    if let Some(pk) = a.pick.as_mut() {
                        let max = pk.items.len().saturating_sub(PICK_MAX);
                        pk.top = if up { pk.top.saturating_sub(1) } else { (pk.top + 1).min(max) };
                    }
                });
                InvalidateRect(hwnd, null(), 0);
                0
            }
            WM_MOUSEWHEEL => {
                let delta = (wp >> 16) as i16;
                let on_sidebar = is_list_layout() && {
                    let mut pt = POINT { x: lp as i16 as i32, y: (lp >> 16) as i16 as i32 };
                    ScreenToClient(hwnd, &mut pt);
                    let dpi = APP.with_borrow(|a| a.dpi.max(1));
                    pt.x >= 0 && pt.x < SIDE * dpi / 96
                };
                if on_sidebar {
                    let mut rc: RECT = std::mem::zeroed();
                    GetClientRect(hwnd, &mut rc);
                    let step = -((delta as i32) * NAV_H / 120);
                    APP.with_borrow_mut(|a| {
                        let max = nav_max_scroll(a.pages.len(), rc.bottom * 96 / a.dpi.max(1));
                        a.nav_scroll = (a.nav_scroll + step).clamp(0, max);
                        a.nav_hover = None;
                    });
                } else {
                    let by = home::FX.with_borrow_mut(|f| f.wheel(delta));
                    APP.with_borrow_mut(|a| a.hover = None);
                    clamp_scroll(hwnd, by);
                }
                InvalidateRect(hwnd, null(), 0);
                0
            }
            WM_VSCROLL => scrollbar::on_vscroll(hwnd, wp),
            winrust_common::touch::WM_GESTURENOTIFY => {
                winrust_common::touch::allow_vertical_pan(hwnd);
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            winrust_common::touch::WM_GESTURE if APP.with_borrow(|a| a.pick.is_some()) => {
                let step = (28 * APP.with_borrow(|a| a.dpi.max(96)) / 96).max(1);
                if let Some(steps) = winrust_common::touch::vertical_pan_steps(hwnd, lp, step) {
                    if steps != 0 {
                        APP.with_borrow_mut(|a| {
                            if let Some(pk) = a.pick.as_mut() {
                                let max = pk.items.len().saturating_sub(PICK_MAX);
                                pk.top = if steps < 0 {
                                    pk.top.saturating_sub(steps.unsigned_abs() as usize)
                                } else {
                                    (pk.top + steps as usize).min(max)
                                };
                            }
                        });
                        InvalidateRect(hwnd, null(), 0);
                    }
                    0
                } else {
                    DefWindowProcW(hwnd, msg, wp, lp)
                }
            }
            winrust_common::touch::WM_GESTURE => {
                let dpi = APP.with_borrow(|a| a.dpi.max(96) as u32);
                if let Some(dy) = winrust_common::touch::vertical_pan_logical(hwnd, lp, dpi) {
                    if dy != 0 {
                        APP.with_borrow_mut(|a| a.hover = None);
                        clamp_scroll(hwnd, dy);
                        InvalidateRect(hwnd, null(), 0);
                    }
                    0
                } else {
                    DefWindowProcW(hwnd, msg, wp, lp)
                }
            }
            WM_TIMER if wp == 2 => {
                let (page, n) = APP.with_borrow_mut(|a| {
                    a.ticks += 1;
                    (a.page, a.ticks)
                });
                if page == NET_PAGE && n % 8 == 0 {
                    wifi::scan(); // about every 30 s; the result arrives as an event
                }
                if page == BT_PAGE {
                    bt::refresh(ping);
                }
                // not in the middle of a scroll: reading the rows would stall a frame
                if page != APPS_PAGE && !APP.with_borrow(|a| a.home) && !home::FX.with_borrow(|f| f.moving()) {
                    refresh_page(hwnd); // the pages whose values change by themselves
                }
                SetTimer(hwnd, 2, 4000, None);
                0
            }
            WM_TIMER => {
                // the countdown of an unconfirmed display change: at 0 it goes back by itself
                if APP.with_borrow_mut(|a| (a.pending > 0).then(|| a.pending -= 1).is_some_and(|_| a.pending == 0)) {
                    finish_confirm(hwnd, false);
                } else {
                    InvalidateRect(hwnd, null(), 0);
                }
                0
            }
            WM_MOUSEMOVE => on_mousemove(hwnd, lp),
            WM_MOUSELEAVE => {
                let back = home::FX.with_borrow_mut(|f| std::mem::take(&mut f.back_hover));
                let cleared = APP.with_borrow_mut(|a| {
                    let h = a.hover.take().is_some();
                    let n = a.nav_hover.take().is_some();
                    let l = std::mem::take(&mut a.layout_hover);
                    h || n || l
                });
                if cleared || back {
                    InvalidateRect(hwnd, null(), 0);
                }
                0
            }
            WM_LBUTTONUP => {
                ReleaseCapture();
                release_tile(hwnd, lp);
                let dropped = APP.with_borrow_mut(|a| {
                    a.drag = None;
                    a.arr.take().map(|d| (d, a.layout.clone()))
                });
                if let Some((d, mons)) = dropped {
                    let m = mons[d.idx];
                    if d.moved {
                        // flush against the nearest edge of another display; Windows refuses gaps and overlaps
                        let others: Vec<_> = mons.iter().enumerate().filter(|(j, _)| *j != d.idx).map(|(_, m)| *m).collect();
                        let (x, y) = display::snap(d.cur.0, d.cur.1, m.w, m.h, &others);
                        if (x, y) != (m.x, m.y) && !display::move_monitor(d.idx, x, y) {
                            APP.with_borrow_mut(|a| a.msg = Some(t!("Windows не приняла такое расположение", "Windows did not accept that arrangement", ja: "Windows がその配置を受け付けませんでした", pt: "O Windows não aceitou essa disposição", zh: "Windows 未接受该排列", es: "Windows no aceptó esa disposición", de: "Windows hat diese Anordnung nicht akzeptiert", fr: "Windows n’a pas accepté cette disposition", tr: "Windows bu ekran düzenini kabul etmedi", tw: "Windows 未接受該排列方式", uk: "Windows не прийняла таке розташування").into()));
                        }
                    } else {
                        display::select_monitor(d.idx); // a click picks the display the rows below act on
                    }
                    refresh_page(hwnd);
                    InvalidateRect(hwnd, null(), 0);
                }
                0
            }
            WM_LBUTTONDOWN => on_lbuttondown(hwnd, lp),
            WM_RBUTTONUP => {
                wifi_menu(hwnd, (lp & 0xFFFF) as i16 as i32, (lp >> 16) as i16 as i32);
                0
            }
            WM_KEYDOWN => on_keydown(hwnd, wp),
            WM_DESTROY => {
                frame::shutdown();
                KillTimer(hwnd, 4);
                // closed during the countdown: nobody confirmed the new display settings
                if APP.with_borrow(|a| a.pending > 0) {
                    display::revert();
                }
                home::clear_cache();
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}
