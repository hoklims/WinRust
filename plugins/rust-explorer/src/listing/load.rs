//! rust-explorer: icon group headers, loading folder rows, and row-diff tests.

use super::rows::{changed_at, maybe_auto_calc_folder_sizes, rows_of};
use super::select::list_view;
use super::{bucket_name, folder_path, group_on, insert_headers};
use crate::*;
#[cfg(test)]
use super::rows::{folder_names_for, rows_changed_from, rows_differ};

/// The group list folds its groups itself: read the folded ones back into `State.collapsed` before it is cleared or left.
pub(crate) fn sync_group_state() {
    let (list, on) = ST.with_borrow(|st| (st.glist, st.grouped_icons));
    if !on || list.is_null() { return; }
    unsafe {
        for b in 0..8usize {
            let mut g: LVGROUP = std::mem::zeroed();
            g.cbSize = size_of::<LVGROUP>() as u32;
            g.mask = LVGF_STATE;
            g.stateMask = LVGS_COLLAPSED;
            g.iGroupId = b as i32 + 1;
            if SendMessageW(list, LVM_GETGROUPINFO, b + 1, &mut g as *mut _ as isize) >= 0 {
                let folded = g.state & LVGS_COLLAPSED != 0;
                ST.with_borrow_mut(|st| if folded { st.collapsed |= 1 << b; } else { st.collapsed &= !(1 << b); });
            }
        }
    }
}

/// What the grouped icon list was filled with: the list, the picture size, and each item's label and group.
type Filled = (isize, i32, Vec<(String, i32)>);
thread_local! { static FILLED: RefCell<Option<Filled>> = const { RefCell::new(None) }; }

/// An item of the grouped icon list was changed in place: the next load fills it again.
pub(crate) fn icon_groups_changed() { FILLED.set(None); }

/// Fills the grouped icon list (a real, non-virtual list view, so the system draws the date groups and folds them on a
/// click): one group per date heading present, items in the details order inside each group.
/// Pictures are asked for as items are painted (LVN_GETDISPINFO), so a big folder does not load them all.
/// `keep` = the same folder is being reloaded: stay where the user scrolled to.
/// Filling takes the list view about half a second per thousand items, so a folder opened again with the same items (other
/// folders use the other list) keeps them, and their places.
pub(crate) unsafe fn fill_icon_groups(list: HWND, keep: bool) {
    let (specs, present, collapsed) = ST.with_borrow(|st| {
        let mut present = [false; 8];
        let specs: Vec<(String, i32)> = st.rows.iter().filter(|r| !r.hdr).map(|r| {
            let b = r.grp.clamp(0, 7) as usize;
            present[b] = true;
            (shown_name(&r.name, false), b as i32 + 1)
        }).collect();
        (specs, present, st.collapsed)
    });
    let mut was = POINT { x: 0, y: 0 };
    if keep { put(list, LVM_GETORIGIN, 0, &mut was as *mut _ as isize); }
    let fill = Some((list as isize, thumb(), specs));
    if FILLED.with_borrow(|f| *f != fill) { unsafe { insert_icon_groups(list, &fill.as_ref().unwrap().2, present) }; }
    FILLED.set(fill);
    unsafe {
        let mut none: LVITEMW = std::mem::zeroed();
        none.stateMask = LVIS_SELECTED | LVIS_FOCUSED;
        put(list, LVM_SETITEMSTATE, usize::MAX, &none as *const _ as isize);
        for b in 0..8usize {
            if !present[b] { continue; }
            let mut g: LVGROUP = std::mem::zeroed();
            g.cbSize = size_of::<LVGROUP>() as u32;
            g.mask = LVGF_STATE;
            g.iGroupId = b as i32 + 1;
            g.stateMask = LVGS_COLLAPSED;
            g.state = if collapsed & (1 << b) != 0 { LVGS_COLLAPSIBLE | LVGS_COLLAPSED } else { LVGS_COLLAPSIBLE };
            put(list, LVM_SETGROUPINFO, b + 1, &g as *const _ as isize);
        }
    }
    let mut now = POINT { x: 0, y: 0 };
    put(list, LVM_GETORIGIN, 0, &mut now as *mut _ as isize);
    put(list, LVM_SCROLL, 0, (was.y - now.y) as isize);
}

unsafe fn insert_icon_groups(list: HWND, specs: &[(String, i32)], present: [bool; 8]) {
    unsafe {
        // else the list measures every name again for each of the steps below: seconds in a big folder
        put(list, WM_SETREDRAW, 0, 0);
        put(list, LVM_DELETEALLITEMS, 0, 0);
        put(list, LVM_ENABLEGROUPVIEW, 1, 0);
        for b in 0..8usize { put(list, LVM_REMOVEGROUP, b + 1, 0); }
        for b in 0..8usize {
            if !present[b] { continue; }
            let title = bucket_name(b);
            let mut hdr = w(title);
            let mut g: LVGROUP = std::mem::zeroed();
            g.cbSize = size_of::<LVGROUP>() as u32;
            g.mask = LVGF_HEADER | LVGF_GROUPID | LVGF_STATE;
            g.pszHeader = hdr.as_mut_ptr();
            g.cchHeader = title.encode_utf16().count() as i32;
            g.iGroupId = b as i32 + 1;
            g.stateMask = LVGS_COLLAPSIBLE | LVGS_COLLAPSED;
            g.state = LVGS_COLLAPSIBLE; // laid out unfolded first, so fit_group_metrics can measure the heading band
            put(list, LVM_INSERTGROUP, usize::MAX, &g as *const _ as isize);
        }
        for (i, (label, gid)) in specs.iter().enumerate() {
            let mut text = w(label);
            let mut it: LVITEMW = std::mem::zeroed();
            it.mask = LVIF_TEXT | LVIF_GROUPID | LVIF_IMAGE;
            it.iItem = i as i32;
            it.pszText = text.as_mut_ptr();
            it.iGroupId = *gid;
            it.iImage = -1; // I_IMAGECALLBACK
            put(list, LVM_INSERTITEMW, 0, &it as *const _ as isize);
        }
        put(list, WM_SETREDRAW, 1, 0);
        ui::fit_group_metrics(list); // every heading row (folded or not) is one ROW_H tall
    }
}

pub(crate) fn load(h: HWND, dir: PathBuf) {
    let dir = folder_path::normalize(dir);
    let moved = ST.with_borrow(|st| st.dir != dir);
    if moved { wm::NETWORK_NAV.bump(); }
    let seen = changed_at(&dir); // taken before reading, so a change in between is not missed
    let sort = (SORT_COL.load(Relaxed), SORT_ASC.load(Relaxed));
    let set_sort = |(col, asc)| { SORT_COL.store(col, Relaxed); SORT_ASC.store(asc, Relaxed); };
    if !desk() {
        set_sort(folders::sort_of(&dir)); // each folder has its own
        clear_search_live();
        ui::set_search(None); // a folder again: the pill shows its path, and rows group again
        ui::place_edit(ST.with_borrow(|st| st.tab));
    }
    let Some(rows) = rows_of(&dir) else { set_sort(sort); return };
    if moved && !desk() { folders::visited(&dir); }
    load_rows(h, dir, seen, rows);
}

pub(super) fn load_rows(h: HWND, dir: PathBuf, seen: Option<std::time::SystemTime>, mut rows: Vec<Row>) {
    let from = cur_dir(); // going up from it selects the folder we were in (#879)
    sync_group_state(); // the icon list's own folds are about to be rebuilt or hidden
    let (same, thumbs, prev_collapsed, old_active) = ST.with_borrow(|st| (st.dir == dir, st.thumbs, st.collapsed, st.list));
    let collapsed = if same { prev_collapsed } else { 0 };
    let grouped = group_on(&dir);
    let grouped_icons = thumbs && grouped;
    let mut hidden: [Vec<Row>; 8] = std::array::from_fn(|_| Vec::new());
    if grouped && !grouped_icons { hidden = insert_headers(&mut rows, collapsed); }
    SEEN_CHANGE.set(seen);
    if !desk() { before_load(same); }
    ABSORB_POLLS.set(0);
    if !desk() { unsafe { SetWindowTextW(h, w(&address_text(&dir)).as_ptr()) }; }
    // before the rows change: anything below may repaint the list, and a picture asked for then under the old
    // listing's number was dropped on arrival while its row stayed "asked", blank until Refresh
    reset_thumbs();
    if !same { cancel_dir_sizes(); }
    let (list, main_list, glist, tab, edit, active, n) = ST.with_borrow_mut(|st| {
        if let Some(t) = st.tabs.get_mut(st.active) { t.set_dir(dir.clone()); }
        st.dir = dir.clone(); st.rows = rows; st.hidden = hidden; st.collapsed = collapsed;
        st.grouped_icons = grouped_icons;
        st.list = if grouped_icons { st.glist } else { st.main_list };
        if !NAV.load(Relaxed) { st.hist.visit(dir.clone()); }
        (st.list, st.main_list, st.glist, st.tab, st.edit, st.active, st.rows.len())
    });
    if !desk() {
        unsafe {
            if grouped_icons { ShowWindow(main_list, SW_HIDE); ShowWindow(glist, SW_SHOW); }
            else { ShowWindow(glist, SW_HIDE); ShowWindow(main_list, SW_SHOW); }
            if old_active != list && GetFocus() == old_active { SetFocus(list); }
            let mut cr: RECT = std::mem::zeroed();
            GetClientRect(h, &mut cr);
            ui::layout_children(cr.right, cr.bottom);
        }
    }
    unsafe { SetWindowTextW(edit, w(&address_text(&dir)).as_ptr()) };
    shellwin::navigated(&dir);
    if !desk() { list_view(list, this_pc(&dir)); unsafe { ui::measure_columns(main_list, same) }; ui::place_edit(tab); }
    tab_text(tab, active, &label(&dir), false);
    ui::nav_dirty(); // the pane highlights where we are
    if desk() {
        put(list, LVM_DELETEALLITEMS, 0, 0);
        desk::fill(list, n);
    } else if grouped_icons {
        unsafe { fill_icon_groups(list, same && old_active == list); }
    } else if same {
        let mut none: LVITEMW = unsafe { std::mem::zeroed() };
        none.stateMask = LVIS_SELECTED | LVIS_FOCUSED;
        put(list, LVM_SETITEMSTATE, usize::MAX, &none as *const _ as isize); // rows moved: selection would hit others
        put(list, LVM_SETITEMCOUNT, n, 2); // LVSICF_NOSCROLL
    } else {
        put(list, LVM_DELETEALLITEMS, 0, 0);
        put(list, LVM_SETITEMCOUNT, n, 0);
    }
    unsafe { InvalidateRect(list, ptr::null(), 0) }; // one full repaint: no row of the folder or tab we left stays on screen
    if let Some(child) = (!desk()).then(|| came_from(&from, &dir)).flatten() {
        select_row(&child);
    }
    if !desk() {
        maybe_auto_calc_folder_sizes(h, &dir);
        details::refresh(); // a new folder or a new selection: the details pane follows
    }
}

/// The folder directly inside `dir` that leads to `from`; None when `from` is not below `dir`.
fn came_from(from: &std::path::Path, dir: &std::path::Path) -> Option<String> {
    Some(from.strip_prefix(dir).ok()?.components().next()?.as_os_str().to_string_lossy().into_owned())
}

#[cfg(test)]
#[test]
fn came_from_names_the_child_we_left() {
    use std::path::Path;
    let of = |f: &str, d: &str| came_from(Path::new(f), Path::new(d));
    assert_eq!(of(r"C:\a\b\c", r"C:\a").as_deref(), Some("b"));
    assert_eq!(of(r"C:\a", r"C:\a"), None);
    assert_eq!(of(r"C:\a", r"C:\a\b"), None);
}

#[cfg(test)]
#[test]
fn identical_desktop_rows_do_not_need_a_reload() {
    let row = |name: &str, time: u64| Row { name: name.into(), dir: false, size: 10, time, icon: -1, thumb: -2, hdr: false, grp: 0 };
    let old = [row("one.txt", 5), row("two.txt", 6)];
    let same = [row("one.txt", 5), row("two.txt", 6)];
    let shown: Vec<&Row> = old.iter().collect();
    assert!(!rows_differ(&shown, &same));
    assert!(rows_differ(&shown, &[row("one.txt", 5), row("two.txt", 7)]));
    assert!(rows_differ(&shown, &[row("one.txt", 5)]));
    assert!(rows_differ(&shown, &[row("one.txt", 5), row("three.txt", 6)]));
}

#[cfg(test)]
#[test]
fn rows_changed_from_skips_unchanged_and_catches_dir_mismatch_or_size_change() {
    let dir = PathBuf::from(r"C:\__rx_test_dir__");
    let row = |name: &str, size: u64, time: u64| Row { name: name.into(), dir: false, size, time, icon: -1, thumb: -2, hdr: false, grp: 0 };
    let old = ST.with_borrow_mut(|st| {
        (std::mem::replace(&mut st.dir, dir.clone()), std::mem::replace(&mut st.rows, vec![row("a.txt", 10, 5)]))
    });
    assert!(!rows_changed_from(&dir, &[row("a.txt", 10, 5)]));
    assert!(rows_changed_from(&dir, &[row("a.txt", 11, 5)]));
    assert!(rows_changed_from(&PathBuf::from(r"C:\__other__"), &[row("a.txt", 10, 5)]));
    ST.with_borrow_mut(|st| { st.dir = old.0; st.rows = old.1; });
}

#[cfg(test)]
#[test]
fn rows_changed_from_includes_folded_group_rows() {
    let dir = PathBuf::from(r"C:\__rx_folded_dir__");
    let file = |name: &str, grp: i8| Row { name: name.into(), dir: false, size: 10, time: 5, icon: -1, thumb: -2, hdr: false, grp };
    let hdr = |grp: i8| Row { name: String::new(), dir: false, size: 0, time: 0, icon: -1, thumb: -2, hdr: true, grp };
    let mut hidden: [Vec<Row>; 8] = std::array::from_fn(|_| Vec::new());
    hidden[1].push(file("folded.txt", 1));
    let old = ST.with_borrow_mut(|st| (
        std::mem::replace(&mut st.dir, dir.clone()),
        std::mem::replace(&mut st.rows, vec![hdr(0), file("open.txt", 0), hdr(1)]),
        std::mem::replace(&mut st.hidden, hidden),
    ));
    assert!(!rows_changed_from(&dir, &[file("open.txt", 0), file("folded.txt", 1)]));
    assert!(rows_changed_from(&dir, &[file("open.txt", 0), file("changed.txt", 1)]));
    ST.with_borrow_mut(|st| { st.dir = old.0; st.rows = old.1; st.hidden = old.2; });
}

#[cfg(test)]
#[test]
fn folder_names_for_selects_only_matching_folders() {
    let dir = Path::new(r"C:\work");
    let rows = vec![
        Row { name: "src".into(), dir: true, size: SIZE_UNKNOWN, time: 0, icon: -1, thumb: -2, hdr: false, grp: 0 },
        Row { name: "readme.md".into(), dir: false, size: 42, time: 0, icon: -1, thumb: -2, hdr: false, grp: 0 },
        Row { name: "target".into(), dir: true, size: 100, time: 0, icon: -1, thumb: -2, hdr: false, grp: 0 },
    ];
    let picked = vec![PathBuf::from(r"C:\work\src"), PathBuf::from(r"C:\work\readme.md")];
    assert_eq!(folder_names_for(dir, &rows, &picked), vec![("src".to_string(), 0)]);
}

