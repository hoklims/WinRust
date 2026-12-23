//! rust-explorer: reading a folder into rows, sorting and grouping them.
//! (split out of main.rs; shares its items through `super::*`).
#[cfg(test)]
pub(super) use load::fill_icon_groups;
#[cfg(test)]
pub(super) use rows::rows_of;

mod folder_path;
mod load;
mod rows;
mod select;

use super::*;
pub(super) use load::{icon_groups_changed, load, sync_group_state};
pub(super) use rows::{
    calc_dir_folder_sizes, changed_at, date_text, desk_rows_changed, folder_names_for,
    maybe_auto_calc_folder_sizes, refresh_if_changed, resort_by_size, size_text,
    type_text,
};
pub(super) use select::{apply_selection, list_view, reload, select_paths, selected};
pub(crate) use select::small_columns;
pub(super) use winrust_common::files::name_key;

#[derive(Clone, Copy)]
pub(super) struct BucketCtx { pub(super) today: i64, pub(super) off: i64, pub(super) week_start: i64, pub(super) last_week_start: i64, pub(super) month_start: i64, pub(super) prev_month_start: i64, pub(super) year_start: i64 }

thread_local! {
    // (today's local day number, local - UTC in ticks, and the local day numbers the headings start at)
    pub(super) static BCTX: std::cell::Cell<BucketCtx> = const { std::cell::Cell::new(BucketCtx { today: 0, off: 0, week_start: 0, last_week_start: 0, month_start: 0, prev_month_start: 0, year_start: 0 }) };
}

/// Sorts by a key made once per item; equal ones keep their order, both ways.
pub(super) fn sort_by<T, K: Ord>(v: &mut [T], asc: bool, key: impl Fn(&T) -> K) {
    if asc { v.sort_by_cached_key(key) } else { v.sort_by_cached_key(|x| std::cmp::Reverse(key(x))) }
}

/// Folders first (unless "Folders first" is off in the folder's menu, #162); inside each group by the column (0 name, 1 size, 2 modified), ties by name.
/// With `grouped` the rows are then ordered by date bucket, so each date heading is followed by its files.
pub(super) fn sort_rows(rows: &mut [Row], col: usize, asc: bool, grouped: bool) {
    fn key(r: &Row) -> &str { r.name.rsplit('\\').next().unwrap_or("") }
    let mixed = !desk() && mixed_marker().exists();
    // by name first: each later sort keeps the order of the rows that are equal for it
    sort_by(rows, asc || (1..=3).contains(&col), |r| name_key(key(r)));
    match col {
        1 => sort_by(rows, asc, |r| r.time),
        2 => sort_by(rows, asc, |r| type_text(&r.name, r.dir)),
        3 => sort_by(rows, asc, |r| if r.size == SIZE_UNKNOWN { 0 } else { r.size }),
        _ => {}
    }
    if !mixed { rows.sort_by_key(|r| !r.dir); }

    // grouped by date: the groups are contiguous (the stable sort keeps the order above inside each one)
    if grouped {
        bucket_refresh();
        rows.sort_by(|a, b| bucket(a.time).cmp(&bucket(b.time)));
    }
    for r in rows { r.grp = if grouped { bucket(r.time) as i8 } else { -1 }; }
}

/// The date headings of "Group by date", in bucket order: shown above the rows of each group.
pub(super) fn bucket_name(i: usize) -> &'static str {
    [
        t!("Сегодня", "Today", ja: "今日", pt: "Hoje", zh: "今天", es: "Hoy", de: "Heute", fr: "Aujourd’hui", tr: "Bugün", tw: "今天", uk: "Сьогодні"),
        t!("Вчера", "Yesterday", ja: "昨日", pt: "Ontem", zh: "昨天", es: "Ayer", de: "Gestern", fr: "Hier", tr: "Dün", tw: "昨天", uk: "Учора"),
        t!("Ранее на этой неделе", "Earlier this week", ja: "今週", pt: "No início desta semana", zh: "本周早些时候", es: "Anteriormente esta semana", de: "Früher in dieser Woche", fr: "Plus tôt cette semaine", tr: "Bu hafta", tw: "本週較早", uk: "Раніше цього тижня"),
        t!("На прошлой неделе", "Last week", ja: "先週", pt: "Semana passada", zh: "上周", es: "La semana pasada", de: "Letzte Woche", fr: "La semaine dernière", tr: "Geçen hafta", tw: "上週", uk: "Минулого тижня"),
        t!("Ранее в этом месяце", "Earlier this month", ja: "今月", pt: "No início deste mês", zh: "本月早些时候", es: "Anteriormente este mes", de: "Früher in diesem Monat", fr: "Plus tôt ce mois-ci", tr: "Bu ay", tw: "本月較早", uk: "Раніше цього місяця"),
        t!("В прошлом месяце", "Last month", ja: "先月", pt: "Mês passado", zh: "上个月", es: "El mes pasado", de: "Letzter Monat", fr: "Le mois dernier", tr: "Geçen ay", tw: "上個月", uk: "Минулого місяця"),
        t!("Ранее в этом году", "Earlier this year", ja: "今年", pt: "No início deste ano", zh: "今年早些时候", es: "Anteriormente este año", de: "Früher in diesem Jahr", fr: "Plus tôt cette année", tr: "Bu yıl", tw: "今年較早", uk: "Раніше цього року"),
        t!("Давно", "A long time ago", ja: "ずっと前", pt: "Há muito tempo", zh: "很久以前", es: "Hace mucho tiempo", de: "Vor langer Zeit", fr: "Il y a longtemps", tr: "Uzun zaman önce", tw: "很久以前", uk: "Давно"),
    ][i]
}

/// The file is there = the option is on.
pub(super) fn flip_marker(k: &Path) {
    if k.exists() { let _ = fs::remove_file(k); } else { if let Some(d) = k.parent() { let _ = fs::create_dir_all(d); } let _ = fs::write(k, "1"); }
}

/// One window, every folder a tab of it (#313).
pub(super) fn single_marker() -> PathBuf { mixed_marker().with_file_name("single-window") }

pub(super) fn auto_sizes_marker() -> PathBuf { mixed_marker().with_file_name("auto-folder-sizes") }

pub(super) fn mixed_marker() -> PathBuf { PathBuf::from(env::var_os("APPDATA").unwrap_or_default()).join("rust-explorer").join("folders-mixed") }

pub(super) fn group_marker() -> PathBuf { PathBuf::from(env::var_os("APPDATA").unwrap_or_default()).join(r"rust-explorer\group-by-date") }

/// The user turned date grouping off in Downloads (the menu switch there): without this Downloads is grouped like Explorer's.
pub(super) fn group_off_marker() -> PathBuf { PathBuf::from(env::var_os("APPDATA").unwrap_or_default()).join(r"rust-explorer\group-by-date-off") }

pub(super) fn downloads_dir() -> Option<PathBuf> {
    thread_local!(static DIR: std::cell::OnceCell<Option<PathBuf>> = const { std::cell::OnceCell::new() });
    DIR.with(|d| d.get_or_init(|| sh::known_dir(&windows::Win32::UI::Shell::FOLDERID_Downloads)).clone())
}

pub(super) fn same_path(a: &str, b: &str) -> bool { a.trim_end_matches(['\\', '/']).eq_ignore_ascii_case(b.trim_end_matches(['\\', '/'])) }

/// Whether the rows of `dir` are shown under date headings: Windows groups the Downloads folder by date out of the box,
/// and the folder menu can switch grouping on everywhere (or off in Downloads).
pub(super) fn group_on(dir: &Path) -> bool {
    if cfg!(test) || desk() || this_pc(dir) || ui::searching() { return false; }
    if sh::is_portable(&dir.to_path_buf()) { return false; }
    if is_downloads(dir) { !group_off_marker().exists() } else { group_marker().exists() }
}

pub(super) fn is_downloads(dir: &Path) -> bool {
    downloads_dir().is_some_and(|d| same_path(&dir.to_string_lossy(), &d.to_string_lossy()))
}

/// The "Group by date" switch of the folder menu. Downloads (on by default) and all other folders are switched apart.
pub(super) fn set_group(dir: &Path, on: bool) {
    // the marker that has to exist: Downloads records "off", the rest records "on"
    let (marker, want) = if is_downloads(dir) { (group_off_marker(), !on) } else { (group_marker(), on) };
    if want {
        if let Some(d) = marker.parent() { let _ = fs::create_dir_all(d); }
        let _ = fs::write(marker, "1");
    } else {
        let _ = fs::remove_file(marker);
    }
}

/// Takes "now" and the time zone offset once, so bucket() is plain arithmetic while a folder is sorted and painted.
pub(super) fn bucket_refresh() {
    use windows_sys::Win32::{Foundation::{FILETIME, SYSTEMTIME}, Storage::FileSystem::FileTimeToLocalFileTime, System::Time::FileTimeToSystemTime};
    let now = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() / 100) as i64) + 116_444_736_000_000_000;
    let (utc, mut local) = (FILETIME { dwLowDateTime: now as u32, dwHighDateTime: (now >> 32) as u32 }, FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 });
    let local_ticks = if unsafe { FileTimeToLocalFileTime(&utc, &mut local) } != 0 { (local.dwHighDateTime as i64) << 32 | local.dwLowDateTime as i64 } else { now };
    let mut st: SYSTEMTIME = unsafe { std::mem::zeroed() };
    unsafe { FileTimeToSystemTime(&local, &mut st) };
    if st.wYear == 0 { unsafe { FileTimeToSystemTime(&utc, &mut st) }; }
    let (y, m, d) = (st.wYear as i64, st.wMonth as i64, st.wDay as i64);
    let today = local_ticks / DAY;
    // day 0 (1601-01-01) was a Monday; the locale decides which day starts the week
    let weekday = today.rem_euclid(7);
    let week_start = today - (weekday - first_day_of_week()).rem_euclid(7);
    let month_start = today - (d - 1).max(0);
    let (py, pm) = if m <= 1 { (y - 1, 12) } else { (y, m - 1) };
    BCTX.set(BucketCtx {
        today,
        off: local_ticks - now,
        week_start,
        last_week_start: week_start - 7,
        month_start,
        prev_month_start: ymd_day(py, pm, 1),
        year_start: ymd_day(y, 1, 1),
    });
}

/// Days from 1970-01-01 to y-m-d (Howard Hinnant's days_from_civil).
fn civil_days(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The same in FILETIME day numbers (since 1601-01-01).
fn ymd_day(y: i64, m: i64, d: i64) -> i64 { civil_days(y, m, d) + 134_774 }

/// First day of the week in the user's locale: 0 = Monday ... 6 = Sunday.
fn first_day_of_week() -> i64 {
    let mut buf = [0u16; 16];
    let n = unsafe { windows_sys::Win32::Globalization::GetLocaleInfoW(0x0400, 0x0000_100C, buf.as_mut_ptr(), buf.len() as i32) };
    if n > 0 { (buf[0] as i64 - '0' as i64).clamp(0, 6) } else { 0 }
}

/// Which heading a local day number falls under: Today, Yesterday, Earlier this week, Last week, Earlier this month,
/// Last month, Earlier this year, A long time ago.
pub(super) fn bucket_of_day(day: i64, c: &BucketCtx) -> i32 {
    if day >= c.today { 0 }
    else if day >= c.today - 1 { 1 }
    else if day >= c.week_start { 2 }
    else if day >= c.last_week_start { 3 }
    else if day >= c.month_start { 4 }
    else if day >= c.prev_month_start { 5 }
    else if day >= c.year_start { 6 }
    else { 7 }
}

/// Index into BUCKETS of a FILETIME (UTC ticks).
pub(super) fn bucket(time: u64) -> i32 {
    let c = BCTX.get();
    bucket_of_day((time as i64 + c.off) / DAY, &c)
}

/// Puts the date heading rows before the first row of each group and moves the rows of folded groups into `hidden`.
/// The rows must already be sorted by bucket (`sort_rows(.., grouped = true)`).
pub(super) fn insert_headers(rows: &mut Vec<Row>, collapsed: u8) -> [Vec<Row>; 8] {
    bucket_refresh();
    let mut hidden: [Vec<Row>; 8] = std::array::from_fn(|_| Vec::new());
    let mut out = Vec::with_capacity(rows.len() + 8);
    let mut last = -1;
    for mut r in rows.drain(..) {
        let b = if (0..8).contains(&r.grp) { r.grp as usize } else { bucket(r.time).clamp(0, 7) as usize };
        r.grp = b as i8;
        if b as i32 != last {
            last = b as i32;
            out.push(Row { name: format!("?{}", bucket_name(b)), dir: false, size: 0, time: 0, icon: -1, thumb: -1, hdr: true, grp: b as i8 });
        }
        if collapsed & (1 << b) != 0 { hidden[b].push(r); } else { out.push(r); }
    }
    *rows = out;
    hidden
}

/// Folds or unfolds the group of heading row `b` (details view): the rows move between the list and `hidden`.
pub(super) fn toggle_collapse(h: HWND, b: usize) {
    if b >= 8 { return; }
    let (list, n) = ST.with_borrow_mut(|st| {
        let bit = 1u8 << b;
        if st.collapsed & bit == 0 {
            st.collapsed |= bit;
            let mut moved = Vec::new();
            let mut i = 0;
            while i < st.rows.len() {
                if !st.rows[i].hdr && st.rows[i].grp as usize == b { moved.push(st.rows.remove(i)); } else { i += 1; }
            }
            st.hidden[b] = moved;
        } else {
            st.collapsed &= !bit;
            if let Some(pos) = st.rows.iter().position(|r| r.hdr && r.grp as usize == b) {
                let hidden = std::mem::take(&mut st.hidden[b]);
                st.rows.splice(pos + 1..pos + 1, hidden);
            }
        }
        (st.list, st.rows.len())
    });
    unsafe {
        let mut none: LVITEMW = std::mem::zeroed();
        none.stateMask = LVIS_SELECTED | LVIS_FOCUSED;
        put(list, LVM_SETITEMSTATE, usize::MAX, &none as *const _ as isize);
        put(list, LVM_SETITEMCOUNT, n, 2); // LVSICF_NOSCROLL
        InvalidateRect(list, ptr::null(), 0);
        ui::status_dirty(h);
        details::refresh();
    }
}

/// Folds or unfolds a date group in the grouped icon list: the list view's own group is collapsed or expanded, and
/// `State.collapsed` follows so the other view and a reload agree with it.
pub(super) fn toggle_icon_group(list: HWND, b: usize) {
    if b >= 8 { return; }
    let folded = ST.with_borrow_mut(|st| {
        let bit = 1u8 << b;
        let fold = st.collapsed & bit == 0;
        if fold { st.collapsed |= bit; } else { st.collapsed &= !bit; }
        fold
    });
    unsafe {
        let mut g: LVGROUP = std::mem::zeroed();
        g.cbSize = size_of::<LVGROUP>() as u32;
        g.mask = LVGF_STATE;
        g.iGroupId = b as i32 + 1;
        g.stateMask = LVGS_COLLAPSED;
        g.state = LVGS_COLLAPSIBLE | if folded { LVGS_COLLAPSED } else { 0 };
        put(list, LVM_SETGROUPINFO, b + 1, &g as *const _ as isize);
        let mut none: LVITEMW = std::mem::zeroed();
        none.stateMask = LVIS_SELECTED | LVIS_FOCUSED;
        put(list, LVM_SETITEMSTATE, usize::MAX, &none as *const _ as isize); // a heading click is not a file selection
        InvalidateRect(list, ptr::null(), 0);
        details::refresh();
    }
}

/// Sorts the rows for a column click, keeping folded groups folded and the rows of folded groups in the sort.
pub(super) fn sort_and_regroup(st: &mut State, col: usize, asc: bool) -> usize {
    for v in st.hidden.iter_mut() { st.rows.append(v); }
    st.rows.retain(|r| !r.hdr);
    let grouped = group_on(&st.dir);
    sort_rows(&mut st.rows, col, asc, grouped);
    st.hidden = std::array::from_fn(|_| Vec::new());
    if grouped { let collapsed = st.collapsed; st.hidden = insert_headers(&mut st.rows, collapsed); }
    st.rows.iter_mut().for_each(|r| r.thumb = -2);
    st.rows.len()
}

