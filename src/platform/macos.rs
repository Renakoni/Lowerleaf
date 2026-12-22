use std::{
    cell::RefCell,
    collections::VecDeque,
    env,
    ffi::{CStr, CString, OsStr, c_char},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

unsafe extern "C" {
    fn lowerleaf_listen();
    fn lowerleaf_input_committed();
    fn lowerleaf_document(path: *const c_char, edited: bool) -> bool;
    fn lowerleaf_reset_menu(chinese: bool);
    fn lowerleaf_window_menu(chinese: bool);
    fn lowerleaf_menu(title: *const c_char, nested: bool);
    fn lowerleaf_item(title: *const c_char, key: *const c_char, shift: bool, option: bool);
    fn lowerleaf_enable(tag: usize, enabled: bool);
    fn lowerleaf_available_memory() -> u64;
}

pub fn available_memory() -> Option<u64> {
    match unsafe { lowerleaf_available_memory() } {
        0 => None,
        bytes => Some(bytes),
    }
}

// Atomic replacement changes the inode. Carry user metadata and access
// rules onto the private file without copying the old contents or mtime.
pub fn copy_metadata(path: &Path, dst: &std::fs::File) -> std::io::Result<()> {
    use rustix::fs::{self, CopyfileFlags, Mode, OFlags};
    let src = fs::open(
        path,
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
        Mode::empty(),
    )?;
    let state = fs::copyfile_state_alloc()?;
    // SAFETY: this state belongs to this one synchronous call. Free it on
    // both success and failure before propagating either result.
    unsafe {
        let copied = fs::fcopyfile(src, dst, state, CopyfileFlags::ACL | CopyfileFlags::XATTR);
        let freed = fs::copyfile_state_free(state);
        copied?;
        freed?;
    }
    Ok(())
}

// Launch Services doesn't run a login shell. Preserve explicit tool choices
// and add only known installation directories, never the project directory.
pub fn initialize() {
    let mut paths: Vec<_> =
        env::split_paths(&env::var_os("PATH").unwrap_or_else(|| "/usr/bin:/bin".into())).collect();
    let home = env::var_os("HOME").map(PathBuf::from);
    let defaults =
        ["/Library/TeX/texbin", "/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from);
    for path in defaults
        .into_iter()
        .chain(home.map(|p| p.join("texlive/bin/universal-darwin")))
    {
        if path.is_absolute() && path.is_dir() && !paths.contains(&path) {
            paths.push(path);
        }
    }
    if let Ok(value) = env::join_paths(paths) {
        // Called at main entry, before any threads or AppKit initialization.
        unsafe { env::set_var("PATH", value) };
    }
    unsafe { lowerleaf_listen() };
    RUNNING.set(true);
}

pub fn is_running() -> bool {
    RUNNING.get()
}

pub fn finish_mouse_commit(events: &[eframe::egui::Event]) {
    use eframe::egui::{Event, ImeEvent};
    // A fast typist can already have started a new preedit in this batch.
    for event in events.iter().rev() {
        match event {
            Event::Ime(ImeEvent::Preedit(_)) => break,
            Event::Ime(ImeEvent::Commit(_)) => {
                if is_running() {
                    unsafe { lowerleaf_input_committed() };
                }
                break;
            }
            _ => {}
        }
    }
}

// Finder and the menu bar both run on the AppKit thread. A single FIFO
// preserves their order while the editor finishes a keystroke or a save.
pub enum Event {
    Open { path: PathBuf, additional: bool },
    Menu(usize),
}

thread_local! {
    static RUNNING: std::cell::Cell<bool> = const {std::cell::Cell::new(false)};
    static EVENTS: RefCell<VecDeque<Event>> = const {RefCell::new(VecDeque::new())};
    static REPRESENTED: RefCell<Option<(Option<PathBuf>, bool)>> = const { RefCell::new(None) };
    static FINISH_INPUT: std::cell::Cell<bool> = const {std::cell::Cell::new(false)};
    static GUI: std::cell::OnceCell<eframe::egui::Context> = const {std::cell::OnceCell::new()};
}

fn wake() {
    GUI.with(|gui| {
        if let Some(ctx) = gui.get() {
            ctx.request_repaint()
        }
    });
}

#[unsafe(no_mangle)]
unsafe extern "C" fn lowerleaf_open(path: *const c_char, additional: bool) {
    if !path.is_null() {
        // Copy NSURL's borrowed file system representation during the callback.
        let path = OsStr::from_bytes(unsafe { CStr::from_ptr(path) }.to_bytes());
        EVENTS.with_borrow_mut(|q| {
            q.push_back(Event::Open {
                path: path.into(),
                additional,
            })
        });
        wake();
    }
}

#[unsafe(no_mangle)]
extern "C" fn lowerleaf_action(tag: usize) {
    EVENTS.with_borrow_mut(|q| q.push_back(Event::Menu(tag)));
    wake();
}

#[unsafe(export_name = "lowerleaf_finish_input")]
pub extern "C" fn prompt_for_input() {
    FINISH_INPUT.set(true);
    wake();
}

pub fn input_prompt(composing: bool) -> bool {
    if !composing {
        FINISH_INPUT.set(false);
    }
    FINISH_INPUT.get()
}

pub fn represent(path: Option<&Path>, edited: bool) {
    if !is_running() {
        return;
    }
    REPRESENTED.with_borrow_mut(|last| {
        if last
            .as_ref()
            .is_some_and(|(prev, dirty)| prev.as_deref() == path && *dirty == edited)
        {
            return;
        }
        let name = path.and_then(|p| CString::new(p.as_os_str().as_bytes()).ok());
        if unsafe {
            lowerleaf_document(
                name.as_ref().map_or(std::ptr::null(), |s| s.as_ptr()),
                edited,
            )
        } {
            *last = Some((path.map(Path::to_owned), edited));
        }
    });
}

pub fn pending() -> bool {
    EVENTS.with_borrow(|q| !q.is_empty())
}

pub fn next_event() -> Option<Event> {
    EVENTS.with_borrow_mut(VecDeque::pop_front)
}

pub fn initial_document() -> Option<PathBuf> {
    // The app menu has not been created yet. Consume only the first file.
    match next_event()? {
        Event::Open { path, .. } => Some(path),
        Event::Menu(_) => None,
    }
}

pub fn reset_menu(ctx: &eframe::egui::Context, chinese: bool) {
    // Tags include positions in the recent files submenu. Never dispatch a
    // tag from an old menu to a different command after rebuilding it.
    EVENTS.with_borrow_mut(|q| q.retain(|event| !matches!(event, Event::Menu(_))));
    GUI.with(|gui| {
        gui.get_or_init(|| ctx.clone());
    });
    unsafe { lowerleaf_reset_menu(chinese) }
}
pub fn window_menu(chinese: bool) {
    unsafe { lowerleaf_window_menu(chinese) }
}
pub fn menu(title: &str, nested: bool) {
    let title = CString::new(title).unwrap();
    unsafe { lowerleaf_menu(title.as_ptr(), nested) }
}
pub fn end_submenu() {
    unsafe { lowerleaf_menu(std::ptr::null(), true) }
}
pub fn item(title: &str, key: &str, shift: bool, option: bool) {
    let title = CString::new(title).unwrap();
    let key = CString::new(key).unwrap();
    unsafe { lowerleaf_item(title.as_ptr(), key.as_ptr(), shift, option) }
}
pub fn separator() {
    unsafe { lowerleaf_item(std::ptr::null(), std::ptr::null(), false, false) }
}
pub fn enable(tag: usize, enabled: bool) {
    unsafe { lowerleaf_enable(tag, enabled) }
}
