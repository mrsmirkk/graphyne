//! A console for Graphyne's command-line modes (`graphyne --install-tools`). The release
//! graphyne.exe is a Windows GUI program, which starts without one: it takes the console of the
//! terminal it was started from, or opens its own window when there is none (started by the
//! installer, or from Explorer).

/// Make `println!` reach a console. Returns `true` when Graphyne opened a console window of its
/// own, titled `title` (nobody else will see the output after it closes, so the caller may want
/// to wait for a key before exiting). Elsewhere (and in debug builds, which are console
/// programs): `false`.
pub fn attach(title: &str) -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AllocConsole, AttachConsole, GetConsoleWindow, GetStdHandle, STD_OUTPUT_HANDLE};
        // SAFETY: plain Win32 calls without arguments that point anywhere.
        unsafe {
            // Output already goes somewhere (a console, or a file or pipe it was redirected to).
            let out = GetStdHandle(STD_OUTPUT_HANDLE);
            if !GetConsoleWindow().is_null() || !(out.is_null() || out == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE) {
                return false;
            }
            if AttachConsole(ATTACH_PARENT_PROCESS) != 0 {
                return false;
            }
            if AllocConsole() == 0 {
                return false;
            }
            // Its own title, not graphyne.exe's path.
            let wide: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
            windows_sys::Win32::System::Console::SetConsoleTitleW(wide.as_ptr());
            true
        }
    }
    #[cfg(not(windows))]
    {
        let _ = title;
        false
    }
}

/// Wait for Enter (after [`attach`] opened a console window: the user reads what happened).
pub fn wait_for_enter(prompt: &str) {
    use std::io::{BufRead, Write};
    print!("{prompt}");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    let _ = std::io::stdin().lock().read_line(&mut line);
}
